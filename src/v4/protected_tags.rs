use super::{Pagination, repository};
use crate::{
    App,
    access::{WebResult, missing},
    protection::tags,
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};

fn body(name: &str, level: u8) -> Value {
    json!({"name":name,"create_access_levels":[super::protected_branches::level(level)]})
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    OriginalUri(uri): OriginalUri,
    Query(pagination): Query<Pagination>,
) -> WebResult<Response> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let page = pagination.validate()?;
    let rows: Vec<_> = tags::list(&repo)
        .await?
        .into_iter()
        .map(|(name, level)| body(&name, level))
        .collect();
    let total = rows.len() as u64;
    page.response(&app.origin, &uri, page.slice(rows), total)
}
pub(super) async fn get(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
) -> WebResult<Json<Value>> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let rules = tags::list(&repo).await?;
    Ok(Json(body(&name, *rules.get(&name).ok_or_else(missing)?)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewRule {
    name: String,
    create_access_level: Option<u8>,
}

pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(data): Json<NewRule>,
) -> WebResult<(StatusCode, Json<Value>)> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let level = data.create_access_level.unwrap_or(40);
    let result = body(&data.name, level);
    tags::change(&repo, data.name, Some(level)).await?;
    Ok((StatusCode::CREATED, Json(result)))
}
pub(super) async fn delete(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
) -> WebResult<StatusCode> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    tags::change(&repo, name, None).await?;
    Ok(StatusCode::NO_CONTENT)
}
