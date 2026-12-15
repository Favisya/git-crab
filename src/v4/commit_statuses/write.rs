use super::{external_only, one, repository, resolve};
use crate::{
    App,
    access::{Permission, WebError, WebResult, authenticated_v4, internal},
    ci,
    repository::Repo,
    v4::{
        input::{Input, WriteError, WriteResult},
        parameter_error, pipeline_create, project_error,
    },
};
use axum::{
    Json,
    extract::{FromRequest, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::str::FromStr;
use uuid::Uuid;

#[derive(Default, Deserialize)]
pub(super) struct Params {
    state: Option<String>,
    #[serde(rename = "ref")]
    reference: Option<String>,
    name: Option<String>,
    context: Option<String>,
    target_url: Option<String>,
    description: Option<String>,
    coverage: Option<Value>,
    pipeline_id: Option<Value>,
}

fn invalid(message: Value) -> WriteError {
    (StatusCode::BAD_REQUEST, Json(json!({"message":message}))).into()
}

fn forbidden() -> WebError {
    WebError(StatusCode::FORBIDDEN, "403 Forbidden")
}

fn number<T: FromStr>(value: Option<Value>, error: &'static str) -> WriteResult<Option<T>> {
    let Some(value) = value else { return Ok(None) };
    let text = match value {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => return Err(parameter_error(error).into()),
    };
    text.parse()
        .map(Some)
        .map_err(|_| parameter_error(error).into())
}

struct Entry {
    state: String,
    reference: Option<String>,
    name: String,
    target_url: Option<String>,
    description: Option<String>,
    coverage: Option<f64>,
    pipeline_id: Option<i64>,
}

impl Params {
    fn entry(self, query: Self) -> WriteResult<Entry> {
        let Some(state) = self.state.or(query.state) else {
            return Err(
                parameter_error("state is missing, state does not have a valid value").into(),
            );
        };
        if !matches!(
            state.as_str(),
            "pending" | "running" | "success" | "failed" | "canceled" | "skipped"
        ) {
            return Err(parameter_error("state does not have a valid value").into());
        }
        let name = self
            .name
            .or(query.name)
            .or(self.context)
            .or(query.context)
            .unwrap_or_else(|| "default".into());
        let target_url = self.target_url.or(query.target_url);
        let description = self.description.or(query.description);
        let reference = self.reference.or(query.reference);
        let coverage = number::<f64>(self.coverage.or(query.coverage), "coverage is invalid")?;
        if coverage.is_some_and(|number| !number.is_finite()) {
            return Err(parameter_error("coverage is invalid").into());
        }
        let pipeline_id = number(
            self.pipeline_id.or(query.pipeline_id),
            "pipeline_id is invalid",
        )?;
        Ok(Entry {
            state,
            reference,
            name,
            target_url,
            description,
            coverage,
            pipeline_id,
        })
    }
}

impl Entry {
    fn validate(&self) -> WriteResult<()> {
        if self.name.trim().is_empty() {
            return Err(invalid(json!({"name":["can't be blank"]})));
        }
        if self.name.len() > 2048 || self.name.contains('\0') {
            return Err(invalid(json!({"name":["is invalid"]})));
        }
        for (field, value) in [
            ("ref", &self.reference),
            ("target_url", &self.target_url),
            ("description", &self.description),
        ] {
            if let Some(value) = value {
                if value.chars().count() > 255 {
                    return Err(invalid(
                        json!({(field):["is too long (maximum is 255 characters)"]}),
                    ));
                }
                if value.contains('\0') {
                    return Err(invalid(json!({(field):["is invalid"]})));
                }
            }
        }
        if let Some(url) = self.target_url.as_deref().filter(|s| !s.is_empty())
            && !url::Url::parse(url)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
        {
            return Err(invalid(
                json!({"target_url":["is blocked: Only allowed schemes are http, https"]}),
            ));
        }
        Ok(())
    }
}

pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, sha)): Path<(String, String)>,
    Query(query): Query<Params>,
    request: Request,
) -> WriteResult<(StatusCode, Json<Value>)> {
    let (actor, token) = authenticated_v4(&app.db, &headers)
        .await
        .map_err(project_error)?;
    let params = if headers.contains_key(header::CONTENT_TYPE)
        && !headers
            .get(header::CONTENT_LENGTH)
            .is_some_and(|n| n == "0")
    {
        Input::<Params>::from_request(request, &app)
            .await
            .map_err(|_| parameter_error("Invalid commit status parameters"))?
            .0
    } else {
        Params::default()
    };
    let entry = params.entry(query)?;
    let (project, repo) = repository(&app, actor, &id).await?;
    if repo.permission < Permission::Write {
        return Err(forbidden().into());
    }
    let sha = resolve(&repo, &sha).await?;
    entry.validate()?;
    let (_policy, mut tx, permission) =
        pipeline_create::management_lease(&app, &repo, &token).await?;
    pipeline_create::creation_policy(&mut *tx, repo.id, permission).await?;
    let only_external = external_only(&mut tx, &project).await?;
    // The management lease sets a ten-second PostgreSQL lock_timeout. Using a second
    // timer can race the database and turn the same contention into a 500.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('ci-commit-status:' || $1::uuid::text || ':' || $2::text,0))"
    )
    .bind(repo.id)
    .bind(&sha)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if error.as_database_error().and_then(|db| db.code()).as_deref() == Some("55P03") {
            WebError(StatusCode::CONFLICT, "Another update to this commit status is in progress")
        } else {
            internal(error)
        }
    })?;
    let pipeline = select_pipeline(&mut tx, &repo, permission, &sha, &entry, only_external).await?;
    let id = save(&mut tx, pipeline, &repo.actor, &entry).await?;
    ci::advance(&mut tx, pipeline).await.map_err(internal)?;
    let status = one(&mut tx, &app, pipeline, id).await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, status))
}

async fn containing_branch(repo: &Repo, sha: &str) -> WebResult<String> {
    let output = repo
        .read(
            &[
                "for-each-ref",
                "--contains",
                sha,
                "--sort=refname",
                "--count=1",
                "--format=%(refname)",
                "refs/heads/",
            ],
            4096,
        )
        .await?;
    String::from_utf8_lossy(&output)
        .trim()
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
        .ok_or(WebError(
            StatusCode::NOT_FOUND,
            "404 References for commit Not Found",
        ))
}

#[derive(sqlx::FromRow)]
struct Pipeline {
    id: i64,
    reference: String,
    tag: bool,
    invalid: bool,
}

fn policy_name(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/tags/"))
        .unwrap_or(reference)
}

async fn select_pipeline(
    db: &mut PgConnection,
    repo: &Repo,
    permission: Permission,
    sha: &str,
    entry: &Entry,
    only_external: bool,
) -> WriteResult<i64> {
    let name = entry.reference.as_deref();
    let pipeline=sqlx::query_as::<_,Pipeline>(
        "SELECT id,coalesce(merge_request_ref,branch) AS reference,tag,config_error IS NOT NULL AS invalid
         FROM ci_pipelines WHERE project_id=$1 AND sha=$2 AND NOT imported_history
           AND ($3::bigint IS NULL OR id=$3) AND ($4::text IS NULL OR coalesce(merge_request_ref,branch)=$4)
           AND (NOT $5 OR source='external') ORDER BY id DESC LIMIT 1 FOR UPDATE")
        .bind(repo.id).bind(sha).bind(entry.pipeline_id).bind(name).bind(only_external)
        .fetch_optional(&mut *db).await.map_err(internal)?;
    if let Some(pipeline) = &pipeline {
        if !pipeline_create::ref_allowed(
            repo,
            policy_name(&pipeline.reference),
            pipeline.tag,
            permission,
        )
        .await?
        {
            return Err(forbidden().into());
        }
        if !pipeline.invalid {
            return Ok(pipeline.id);
        }
        if entry.pipeline_id.is_some() {
            return Err(invalid(json!(
                "Cannot add status to pipeline with configuration errors"
            )));
        }
    } else if entry.pipeline_id.is_some() {
        return Err(WebError(
            StatusCode::NOT_FOUND,
            "404 Pipeline for pipeline_id, sha and ref Not Found",
        )
        .into());
    }
    let branch = match name {
        Some(name) if name.trim().is_empty() => {
            return Err(
                WebError(StatusCode::NOT_FOUND, "404 References for commit Not Found").into(),
            );
        }
        Some(name) => name.to_owned(),
        None => match pipeline {
            Some(p) => p.reference,
            None => containing_branch(repo, sha).await?,
        },
    };
    // CE keeps fully qualified refs distinct for lookup and output. Check protection
    // against the actual branch or tag name, including for previously created pipelines.
    let short = policy_name(&branch);
    let tag = if branch.starts_with("refs/heads/") {
        false
    } else if branch.starts_with("refs/tags/") {
        true
    } else if pipeline_create::ref_tip(repo, &format!("refs/tags/{branch}"))
        .await?
        .is_some()
    {
        if pipeline_create::ref_tip(repo, &format!("refs/heads/{branch}"))
            .await?
            .is_some()
        {
            return Err(invalid(json!(
                "Ref is ambiguous - specify refs/heads/<name> or refs/tags/<name>"
            )));
        }
        true
    } else {
        false
    };
    if !pipeline_create::ref_allowed(repo, short, tag, permission).await? {
        return Err(forbidden().into());
    }
    let protected = ci::is_protected(repo, short, tag).map_err(internal)?;
    let iid = ci::next_pipeline_iid(db, repo.id).await.map_err(internal)?;
    let checkout = Uuid::new_v4();
    let id = sqlx::query_scalar(
        "INSERT INTO ci_pipelines
        (project_id,iid,checkout_id,sha,branch,actor,status,source,tag,protected_ref)
        VALUES ($1,$2,$3,$4,$5,$6,$7,'external',$8,$9) RETURNING id",
    )
    .bind(repo.id)
    .bind(iid)
    .bind(checkout)
    .bind(sha)
    .bind(&branch)
    .bind(&repo.actor)
    .bind(&entry.state)
    .bind(tag)
    .bind(protected)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)?;
    ci::retain(repo, checkout, sha).await.map_err(internal)?;
    Ok(id)
}

async fn save(
    db: &mut PgConnection,
    pipeline: i64,
    actor: &str,
    entry: &Entry,
) -> WriteResult<i64> {
    let native: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT FROM ci_jobs WHERE pipeline_id=$1 AND name=$2)")
            .bind(pipeline)
            .bind(&entry.name)
            .fetch_one(&mut *db)
            .await
            .map_err(internal)?;
    if native {
        return Err(invalid(json!({"name":["has already been taken"]})));
    }
    let active=sqlx::query_as::<_,(i64,String)>("SELECT id,status FROM ci_external_statuses
        WHERE pipeline_id=$1 AND name=$2 AND actor=$3 AND NOT retried AND status IN ('pending','running')")
        .bind(pipeline).bind(&entry.name).bind(actor).fetch_optional(&mut *db).await.map_err(internal)?;
    if let Some((id, state)) = active {
        let rejected = match (state.as_str(), entry.state.as_str()) {
            (_, "pending") => Some("enqueue"),
            ("running", "running") => Some("run"),
            ("running", "skipped") => Some("skip"),
            _ => None,
        };
        if let Some(action) = rejected {
            return Err(invalid(json!(format!(
                "Cannot transition status via :{action} from :{state} (Reason(s): Status cannot transition via \"{action}\")"
            ))));
        }
        sqlx::query("UPDATE ci_external_statuses SET status=$2,
            started_at=CASE WHEN $2='running' THEN clock_timestamp() ELSE started_at END,
            finished_at=CASE WHEN $2 IN ('success','failed','canceled') THEN clock_timestamp() END,
            target_url=nullif(coalesce($3,target_url),''),description=nullif(coalesce($4,description),''),
            coverage=coalesce($5,coverage) WHERE id=$1")
            .bind(id).bind(&entry.state).bind(&entry.target_url).bind(&entry.description).bind(entry.coverage)
            .execute(&mut *db).await.map_err(internal)?;
        return Ok(id);
    }
    sqlx::query("UPDATE ci_external_statuses SET retried=true WHERE pipeline_id=$1 AND name=$2 AND NOT retried")
        .bind(pipeline).bind(&entry.name).execute(&mut *db).await.map_err(internal)?;
    let id=sqlx::query_scalar("INSERT INTO ci_external_statuses
        (pipeline_id,name,actor,status,target_url,description,coverage,started_at,finished_at)
        VALUES($1,$2,$3,$4,nullif($5,''),nullif($6,''),$7,
            CASE WHEN $4='running' THEN clock_timestamp() END,
            CASE WHEN $4 IN ('success','failed','canceled') THEN clock_timestamp() END) RETURNING id")
        .bind(pipeline).bind(&entry.name).bind(actor).bind(&entry.state).bind(&entry.target_url)
        .bind(&entry.description).bind(entry.coverage).fetch_one(db).await.map_err(internal)?;
    Ok(id)
}
