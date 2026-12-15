use super::{Pagination, bad_request, ci_jobs, environment_access::Access, issues, profiles};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    repository::Repo,
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, State},
    http::HeaderMap,
    middleware,
    response::Response,
    routing::get,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

mod mutations;

const SELECT: &str = "SELECT d.*, u.api_id actor_id,
    jsonb_build_object('id',e.id,'name',e.name,'slug',e.slug,'external_url',e.external_url,
                       'created_at',e.created_at,'updated_at',e.updated_at) AS environment";
const FROM: &str = " FROM ci_deployment_details d JOIN ci_environments e ON e.id=d.environment_id
    JOIN accounts u ON u.username=d.actor";

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/projects/{id}/deployments",
            get(list).post(mutations::create),
        )
        .route(
            "/projects/{id}/deployments/{deployment}",
            get(detail).put(mutations::update).delete(mutations::remove),
        )
        .route_layer(middleware::from_fn(
            super::ci_job_token_scope::job_token_query,
        ))
}

pub(super) async fn snapshot(app: &App) -> WebResult<Transaction<'static, Postgres>> {
    let mut tx = app.db.begin().await.map_err(internal)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    Ok(tx)
}

#[derive(Deserialize)]
struct Filters {
    #[serde(flatten)]
    pagination: Pagination,
    environment: Option<String>,
    status: Option<String>,
    order_by: Option<String>,
    sort: Option<String>,
    updated_before: Option<DateTime<Utc>>,
    updated_after: Option<DateTime<Utc>>,
    finished_before: Option<DateTime<Utc>>,
    finished_after: Option<DateTime<Utc>>,
}

impl Filters {
    fn order(&self) -> WebResult<(&'static str, &'static str)> {
        let field = match self.order_by.as_deref().unwrap_or("id") {
            "id" | "iid" | "created_at" => "d.id",
            "updated_at" => "d.updated_at",
            "finished_at" => "d.finished_at",
            _ => return Err(bad_request("Invalid deployment sort field")),
        };
        let direction = match self.sort.as_deref().unwrap_or("asc") {
            "asc" => "ASC",
            "desc" => "DESC",
            _ => return Err(bad_request("Invalid deployment sort direction")),
        };
        let status = self.status.as_deref();
        let finished_status = matches!(status, Some("success" | "failed" | "canceled"));
        if status.is_some_and(|s| {
            !matches!(
                s,
                "created" | "running" | "success" | "failed" | "canceled" | "skipped" | "blocked"
            )
        }) {
            return Err(bad_request("Invalid deployment status"));
        }
        let updated = self.updated_before.is_some() || self.updated_after.is_some();
        let finished = self.finished_before.is_some() || self.finished_after.is_some();
        if updated && (finished || field != "d.updated_at") {
            return Err(bad_request(
                "An updated date filter requires updated_at sorting and no finished date filter",
            ));
        }
        if finished && (field != "d.finished_at" || status != Some("success")) {
            return Err(bad_request(
                "A finished date filter requires finished_at sorting and success status",
            ));
        }
        if field == "d.finished_at" && !finished_status {
            return Err(bad_request(
                "Sorting by finished_at requires a finished status",
            ));
        }
        Ok((field, direction))
    }

    fn apply<'a>(&'a self, sql: &mut QueryBuilder<'a, Postgres>, project: Uuid) {
        sql.push(" WHERE d.project_id=").push_bind(project);
        if let Some(name) = self.environment.as_ref().filter(|name| !name.is_empty()) {
            sql.push(" AND e.name=").push_bind(name);
        }
        if let Some(status) = &self.status {
            sql.push(" AND d.status=").push_bind(status);
        }
        for (comparison, boundary) in [
            (" AND d.updated_at <= ", self.updated_before),
            (" AND d.updated_at >= ", self.updated_after),
            (" AND d.finished_at < ", self.finished_before),
            (" AND d.finished_at >= ", self.finished_after),
        ] {
            if let Some(boundary) = boundary {
                sql.push(comparison).push_bind(boundary);
            }
        }
    }
}

#[derive(sqlx::FromRow)]
struct Deployment {
    id: i64,
    iid: i64,
    job_id: Option<i64>,
    actor: String,
    actor_id: i64,
    environment: Value,
    #[sqlx(rename = "ref")]
    ref_: String,
    sha: String,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

async fn values(
    app: &App,
    db: &mut PgConnection,
    ctx: &issues::Context,
    rows: Vec<Deployment>,
    include_environment: bool,
) -> WebResult<Vec<Value>> {
    let mut repo = Repo::authorized(app, ctx.actor.clone(), ctx.project.id, Permission::Read)?;
    repo.project_url = Some(
        app.origin
            .join(&format!("{}/{}", ctx.project.owner, ctx.project.name))
            .map_err(internal)?,
    );
    let ids: Vec<i64> = rows.iter().filter_map(|row| row.job_id).collect();
    let mut jobs = ci_jobs::deployables(app, db, &repo, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let timestamp = |date: DateTime<Utc>| date.to_rfc3339_opts(SecondsFormat::Millis, true);
            let mut value = json!({
                "id": row.id, "iid": row.iid, "ref": row.ref_, "sha": row.sha, "status": row.status,
                "created_at": timestamp(row.created_at), "updated_at": timestamp(row.updated_at),
                "user": profiles::basic(app, row.actor_id, &row.actor),
                "deployable": row.job_id.and_then(|id| jobs.remove(&id)),
            });
            if include_environment {
                value["environment"] = row.environment;
            }
            value
        })
        .collect())
}

pub(super) async fn last_success(
    app: &App,
    db: &mut PgConnection,
    ctx: &issues::Context,
    environment: i64,
) -> WebResult<Value> {
    let row = sqlx::query_as(&format!(
        "{SELECT} {FROM}
        WHERE d.project_id=$1 AND d.environment_id=$2 AND d.status='success'
        ORDER BY d.finished_at DESC NULLS LAST,d.id DESC LIMIT 1"
    ))
    .bind(ctx.project.id)
    .bind(environment)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?;
    let Some(row) = row else {
        return Ok(Value::Null);
    };
    values(app, db, ctx, vec![row], false)
        .await?
        .pop()
        .ok_or_else(missing)
}

async fn detail(
    State(app): State<App>,
    Path((id, deployment)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<Json<Value>> {
    let access = Access::load(&app, &headers, &id, Permission::Read).await?;
    let mut db = access.transaction(&app, &id, Permission::Read).await?;
    let value = deployment_value(&app, &mut db, &access.ctx, deployment).await?;
    db.commit().await.map_err(internal)?;
    Ok(Json(value))
}

async fn deployment_value(
    app: &App,
    db: &mut PgConnection,
    ctx: &issues::Context,
    id: i64,
) -> WebResult<Value> {
    let row = sqlx::query_as(&format!(
        "{SELECT} {FROM} WHERE d.project_id=$1 AND d.id=$2"
    ))
    .bind(ctx.project.id)
    .bind(id)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    values(app, db, ctx, vec![row], true)
        .await?
        .pop()
        .ok_or_else(missing)
}

async fn list(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(filters): Query<Filters>,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &id, Permission::Read).await?;
    let ctx = &access.ctx;
    let (field, direction) = filters.order()?;
    let page = filters.pagination.validate()?;
    let mut db = access.transaction(&app, &id, Permission::Read).await?;
    let mut count = QueryBuilder::new("SELECT count(*)");
    count.push(FROM);
    filters.apply(&mut count, ctx.project.id);
    let total: i64 = count
        .build_query_scalar()
        .fetch_one(&mut *db)
        .await
        .map_err(internal)?;
    let mut select = QueryBuilder::new(SELECT);
    select.push(FROM);
    filters.apply(&mut select, ctx.project.id);
    select
        .push(format!(
            " ORDER BY {field} {direction}, d.id {direction} LIMIT "
        ))
        .push_bind(i64::from(page.size))
        .push(" OFFSET ")
        .push_bind(page.offset() as i64);
    let rows = select
        .build_query_as()
        .fetch_all(&mut *db)
        .await
        .map_err(internal)?;
    let results = values(&app, &mut db, ctx, rows, true).await?;
    db.commit().await.map_err(internal)?;
    page.response(&app.origin, &uri, results, total as u64)
}
