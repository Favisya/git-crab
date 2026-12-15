use super::{LINK_LIMIT, Scope};
use crate::{
    App,
    access::{WebResult, internal, missing},
    v4::{Pagination, bad_request, groups, input::Input},
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(sqlx::FromRow)]
struct ListedGroup {
    id: i64,
    name: String,
    full_path: String,
}

pub(super) async fn list(
    State(app): State<App>,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(page): Query<Pagination>,
) -> WebResult<Response> {
    let page = page.validate()?;
    let mut scope = Scope::manage(&app, &headers, &id, false).await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ci_job_token_group_allowlist WHERE destination_id=$1",
    )
    .bind(scope.project)
    .fetch_one(&mut *scope.tx)
    .await
    .map_err(internal)?;
    let groups: Vec<ListedGroup> = sqlx::query_as(
        "SELECT n.id,n.name,n.full_path FROM ci_job_token_group_allowlist a
         JOIN namespaces n ON n.id=a.group_id
         WHERE a.destination_id=$1 ORDER BY n.id LIMIT $2 OFFSET $3",
    )
    .bind(scope.project)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *scope.tx)
    .await
    .map_err(internal)?;
    scope.tx.commit().await.map_err(internal)?;
    let rows = groups
        .into_iter()
        .map(|group| {
            json!({
                "id": group.id, "name": group.name,
                "web_url": groups::web_url(&app, "group", &group.full_path),
            })
        })
        .collect();
    page.response(&app.origin, &uri, rows, total as u64)
}

#[derive(Deserialize)]
pub(super) struct NewLink {
    target_group_id: i64,
}

pub(super) async fn add(
    State(app): State<App>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    input: Result<Input<NewLink>, Response>,
) -> WebResult<(StatusCode, Json<Value>)> {
    let mut scope = Scope::manage(&app, &headers, &id.to_string(), true).await?;
    let Input(link) = input.map_err(|_| bad_request("A group ID is required"))?;
    let readable: bool = sqlx::query_scalar(
        "SELECT n.visibility='public' OR a.access_level IS NOT NULL
         FROM namespaces n LEFT JOIN namespace_access a ON a.namespace_id=n.id AND a.actor=$2
         WHERE n.id=$1 AND n.kind='group'",
    )
    .bind(link.target_group_id)
    .bind(&scope.actor)
    .fetch_optional(&mut *scope.tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    if !readable {
        return Err(bad_request("The target group is not accessible"));
    }
    let links: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ci_job_token_group_allowlist WHERE destination_id=$1",
    )
    .bind(scope.project)
    .fetch_one(&mut *scope.tx)
    .await
    .map_err(internal)?;
    if links >= LINK_LIMIT {
        return Err(bad_request(
            "The group job token allowlist has reached its limit",
        ));
    }
    let inserted = sqlx::query(
        "INSERT INTO ci_job_token_group_allowlist(destination_id,group_id)
         VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(scope.project)
    .bind(link.target_group_id)
    .execute(&mut *scope.tx)
    .await
    .map_err(internal)?;
    if inserted.rows_affected() == 0 {
        return Err(bad_request(
            "This group is already in the job token allowlist.",
        ));
    }
    scope.tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "source_project_id": scope.api_id, "target_group_id": link.target_group_id,
        })),
    ))
}

pub(super) async fn remove(
    State(app): State<App>,
    Path((id, group)): Path<(i64, i64)>,
    headers: HeaderMap,
) -> WebResult<StatusCode> {
    let mut scope = Scope::manage(&app, &headers, &id.to_string(), true).await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM namespaces WHERE id=$1 AND kind='group')")
            .bind(group)
            .fetch_one(&mut *scope.tx)
            .await
            .map_err(internal)?;
    if !exists {
        return Err(missing());
    }
    let removed = sqlx::query(
        "DELETE FROM ci_job_token_group_allowlist WHERE destination_id=$1 AND group_id=$2",
    )
    .bind(scope.project)
    .bind(group)
    .execute(&mut *scope.tx)
    .await
    .map_err(internal)?;
    if removed.rows_affected() == 0 {
        return Err(bad_request("Target group is not in the job token scope"));
    }
    scope.tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
