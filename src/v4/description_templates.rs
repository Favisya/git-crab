use super::{Pagination, readable_repository};
use crate::{
    App,
    access::{WebError, WebResult, missing},
    repository::{Entry, LIST_LIMIT, Repo, tree_entries},
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::get,
};
use serde_json::{Value, json};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/projects/{id}/templates/{kind}", get(list))
        .route("/projects/{id}/templates/{kind}/{name}", get(detail))
}

// CE stores project description templates directly under these directories in
// the default branch. Resolve that branch once per request, including for lists.
pub(super) async fn entries(repo: &Repo, kind: &str) -> WebResult<Vec<Entry>> {
    let dir = match kind {
        "issues" => ".gitlab/issue_templates",
        "merge_requests" => ".gitlab/merge_request_templates",
        _ => return Err(missing()),
    };
    let Some(commit) = repo.commit(None).await? else {
        return Ok(Vec::new());
    };
    match tree_entries(repo, &commit, dir, false).await {
        Ok(mut entries) => {
            entries.retain(|e| e.kind == "blob" && e.name.ends_with(".md"));
            Ok(entries)
        }
        Err(WebError(StatusCode::NOT_FOUND, _)) => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((id, kind)): Path<(String, String)>,
    Query(query): Query<Pagination>,
) -> WebResult<Response> {
    let (_, repo) = readable_repository(&app, &headers, &id).await?;
    let page = query.validate()?;
    let entries = entries(&repo, &kind).await?;
    let total = entries.len() as u64;
    let names = page
        .slice(entries)
        .into_iter()
        .filter_map(|entry| {
            let name = entry.name.strip_suffix(".md")?;
            Some(json!({"key": name, "name": name}))
        })
        .collect();
    page.response(&app.origin, &uri, names, total)
}

async fn detail(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, kind, name)): Path<(String, String, String)>,
) -> WebResult<Json<Value>> {
    let (_, repo) = readable_repository(&app, &headers, &id).await?;
    if let Some(content) = super::templates::built_in(&kind, &name) {
        return Ok(Json(json!({"name":name,"content":content})));
    }
    let content = content(&repo, &kind, &name).await?.ok_or_else(missing)?;
    Ok(Json(json!({"name": name, "content": content})))
}

pub(super) async fn content(repo: &Repo, kind: &str, name: &str) -> WebResult<Option<String>> {
    let Some(entry) = entries(repo, kind)
        .await?
        .into_iter()
        .find(|e| e.name.strip_suffix(".md") == Some(name))
    else {
        return Ok(None);
    };
    let bytes = repo
        .read(&["cat-file", "blob", &entry.id], LIST_LIMIT)
        .await?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}
