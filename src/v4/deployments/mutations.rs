use super::{deployment_value, issues};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
    ci::environment::{guess_tier, slug},
    repository::Repo,
    v4::{
        bad_request, environment_access::Access, environments, input::Input, pipeline_create, tree,
    },
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

#[derive(Deserialize)]
pub(super) struct NewDeployment {
    environment: String,
    sha: String,
    #[serde(rename = "ref")]
    reference: String,
    #[serde(deserialize_with = "crate::v4::boolean")]
    tag: bool,
    status: String,
}

#[derive(Deserialize)]
pub(super) struct StatusChange {
    status: String,
}

fn transition(status: &str) -> WebResult<&'static str> {
    match status {
        "running" => Ok("run"),
        "success" => Ok("succeed"),
        "failed" => Ok("drop"),
        "canceled" => Ok("cancel"),
        _ => Err(bad_request("status does not have a valid value")),
    }
}

fn invalid(field: &str, message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"message":{(field):[message.into()]}})),
    )
        .into_response()
}

pub(super) async fn create(
    State(app): State<App>,
    Path(path): Path<String>,
    headers: HeaderMap,
    Input(input): Input<NewDeployment>,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &path, Permission::Write).await?;
    let ctx = &access.ctx;
    transition(&input.status)?;
    if !environments::valid_name(&input.environment) {
        return Ok(invalid("name", "is invalid"));
    }
    let repo = Repo::authorized(&app, ctx.actor.clone(), ctx.project.id, ctx.permission)?;
    let _policy = pipeline_create::lock_policy(&repo).await?;
    let mut db = access.transaction(&app, &path, Permission::Write).await?;
    crate::access::require_git_code(&mut *db, repo.id, &ctx.actor, Permission::Read).await?;
    let sha = match tree::resolve(&repo, Some(&input.sha)).await {
        Ok(sha) => sha,
        Err(error) if error.0 == StatusCode::NOT_FOUND => {
            return Ok(invalid("sha", "The commit does not exist"));
        }
        Err(error) => return Err(error),
    };
    match tree::resolve(&repo, Some(&input.reference)).await {
        Ok(_) => {}
        Err(error) if error.0 == StatusCode::NOT_FOUND => {
            return Ok(invalid("ref", "The branch or tag does not exist"));
        }
        Err(error) => return Err(error),
    }
    sqlx::query(
        "INSERT INTO ci_environments(project_id,name,slug,tier) VALUES($1,$2,$3,$4)
        ON CONFLICT DO NOTHING",
    )
    .bind(repo.id)
    .bind(&input.environment)
    .bind(slug(&input.environment))
    .bind(guess_tier(&input.environment))
    .execute(&mut *db)
    .await
    .map_err(internal)?;
    let environment: i64 = sqlx::query_scalar(
        "SELECT id FROM ci_environments WHERE project_id=$1 AND name=$2 FOR NO KEY UPDATE",
    )
    .bind(repo.id)
    .bind(&input.environment)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(|| bad_request("Environment name or slug has already been taken"))?;
    let same: Option<i64> = sqlx::query_scalar("SELECT id FROM (
        SELECT id,ref,sha,tag,status FROM ci_deployment_details WHERE environment_id=$1 AND status='success'
        ORDER BY finished_at DESC NULLS LAST,id DESC LIMIT 1
    ) latest WHERE ref=$2 AND sha=$3 AND tag=$4 AND status=$5")
        .bind(environment).bind(&input.reference).bind(&sha).bind(input.tag).bind(&input.status)
        .fetch_optional(&mut *db).await.map_err(internal)?;
    let id = if let Some(id) = same {
        id
    } else {
        let id = sqlx::query_scalar(
            "WITH counter AS (
            INSERT INTO ci_deployment_counters(project_id,last_iid) VALUES($1,1)
            ON CONFLICT(project_id) DO UPDATE SET last_iid=ci_deployment_counters.last_iid+1
            RETURNING last_iid
        ), stamp AS (SELECT clock_timestamp() AS ts)
        INSERT INTO ci_deployments(iid,project_id,environment_id,created_at,api_ref,api_sha,api_tag,
                                   api_actor,api_status,api_updated_at,api_finished_at)
        SELECT last_iid,$1,$2,ts,$3,$4,$5,$6,$7,ts,CASE WHEN $7<>'running' THEN ts END
        FROM counter,stamp RETURNING id",
        )
        .bind(repo.id)
        .bind(environment)
        .bind(&input.reference)
        .bind(&sha)
        .bind(input.tag)
        .bind(&ctx.actor)
        .bind(&input.status)
        .fetch_one(&mut *db)
        .await
        .map_err(internal)?;
        publish(&mut db, id, &input.status).await?;
        id
    };
    response(&app, db, ctx, id, StatusCode::CREATED).await
}

async fn lock_deployment(
    db: &mut PgConnection,
    project: Uuid,
    id: i64,
) -> WebResult<(i64, Option<i64>, String)> {
    let environment: i64 = sqlx::query_scalar(
        "SELECT e.id FROM ci_environments e JOIN ci_deployments d ON d.environment_id=e.id
        WHERE d.project_id=$1 AND d.id=$2 AND d.deleted_at IS NULL FOR NO KEY UPDATE OF e",
    )
    .bind(project)
    .bind(id)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let (job, status) = sqlx::query_as(
        "SELECT job_id,status FROM ci_deployment_details WHERE project_id=$1 AND id=$2",
    )
    .bind(project)
    .bind(id)
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    Ok((environment, job, status))
}

pub(super) async fn update(
    State(app): State<App>,
    Path((path, id)): Path<(String, i64)>,
    headers: HeaderMap,
    Input(input): Input<StatusChange>,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &path, Permission::Write).await?;
    let ctx = &access.ctx;
    let action = transition(&input.status)?;
    let mut db = access.transaction(&app, &path, Permission::Write).await?;
    let (_, job, status) = lock_deployment(&mut db, ctx.project.id, id).await?;
    if job.is_some() {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "Deployments created using GitLab CI can not be updated using the API",
        ));
    }
    if status == input.status || input.status == "running" {
        return Ok(invalid(
            "status",
            format!("cannot transition via {action:?}"),
        ));
    }
    sqlx::query(
        "WITH stamp AS (SELECT clock_timestamp() AS ts)
        UPDATE ci_deployments SET api_status=$2,api_updated_at=ts,api_finished_at=ts
        FROM stamp WHERE id=$1",
    )
    .bind(id)
    .bind(&input.status)
    .execute(&mut *db)
    .await
    .map_err(internal)?;
    publish(&mut db, id, &input.status).await?;
    response(&app, db, ctx, id, StatusCode::OK).await
}

async fn publish(db: &mut PgConnection, id: i64, status: &str) -> WebResult<()> {
    if status == "success" {
        sqlx::query(
            "UPDATE ci_environments e SET state='available',updated_at=d.api_updated_at,
                      last_ci_job_finished_at=d.api_finished_at,last_ci_job_id=0
            FROM ci_deployments d WHERE d.id=$1 AND d.environment_id=e.id",
        )
        .bind(id)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    }
    sqlx::query("SELECT enqueue_deployment_webhook_by_id($1,$2)")
        .bind(id)
        .bind(status == "success")
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

async fn response(
    app: &App,
    mut db: Transaction<'static, Postgres>,
    ctx: &issues::Context,
    id: i64,
    status: StatusCode,
) -> WebResult<Response> {
    let value = deployment_value(app, &mut db, ctx, id).await?;
    db.commit().await.map_err(internal)?;
    Ok((status, Json(value)).into_response())
}

pub(super) async fn remove(
    State(app): State<App>,
    Path((path, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<StatusCode> {
    let access = Access::load(&app, &headers, &path, Permission::Maintain).await?;
    let ctx = &access.ctx;
    let mut db = access
        .transaction(&app, &path, Permission::Maintain)
        .await?;
    let (environment, _, status) = lock_deployment(&mut db, ctx.project.id, id).await?;
    if status == "running" {
        return Err(bad_request("Cannot destroy running deployment"));
    }
    let latest: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ci_deployment_details WHERE environment_id=$1 AND status='success'
        ORDER BY finished_at DESC NULLS LAST,id DESC LIMIT 1",
    )
    .bind(environment)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?;
    if latest == Some(id) {
        return Err(bad_request("Deployment currently deployed to environment"));
    }
    // Keep the CI job association so the scheduler cannot re-create purged history.
    sqlx::query("UPDATE ci_deployments SET deleted_at=clock_timestamp() WHERE id=$1")
        .bind(id)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    db.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
