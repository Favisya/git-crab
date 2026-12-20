//! Rails endpoints used by the CE command palette.
use super::super::{groups, tree, viewer, web_repository};
use crate::{
    App,
    access::{WebResult, internal, missing},
    repository::LIST_LIMIT,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::Redirect,
};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) async fn files(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project, tail)): Path<(String, String, String)>,
) -> WebResult<Json<Vec<String>>> {
    let reference = tail.strip_suffix(".json").ok_or_else(missing)?;
    let repo = web_repository::open(&app, &headers, &owner, &project).await?;
    let commit = tree::resolve(&repo, Some(reference)).await?;
    let files = repo
        .read(
            &["ls-tree", "-rz", "--name-only", &commit, "--"],
            LIST_LIMIT,
        )
        .await?;
    Ok(Json(
        files
            .split(|b| *b == 0)
            .filter(|name| !name.is_empty())
            .filter_map(|name| std::str::from_utf8(name).ok().map(str::to_owned))
            .collect(),
    ))
}

#[derive(Deserialize)]
pub(super) struct Search {
    term: Option<String>,
    search: Option<String>,
    filter: Option<String>,
    scope: Option<String>,
}

pub(super) async fn autocomplete(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<Search>,
) -> WebResult<Json<Vec<Value>>> {
    let actor = viewer(&app, &headers).await?;
    let term = query.term.as_deref().unwrap_or_default().trim();
    let mut results = Vec::new();
    if actor.is_empty() || term.chars().count() < 3 || query.filter.as_deref() == Some("generic") {
        return Ok(Json(results));
    }
    if matches!(query.scope.as_deref(), None | Some("groups")) {
        for group in groups::profile_group_nodes(&app.db, &actor, Some(term.to_owned()))
            .await?
            .into_iter()
            .take(5)
        {
            results.push(json!({"category":"Groups","id":group.id,"value":group.name,
                "label":group.full_name,"url":format!("/groups/{}",group.full_path),"avatar_url":""}));
        }
    }
    if matches!(query.scope.as_deref(), None | Some("projects")) {
        let projects:Vec<Value>=sqlx::query_scalar(
            "SELECT jsonb_build_object('category','Projects','id',p.api_id,'value',p.display_name,
                'label',p.owner||' / '||p.display_name,'url','/'||p.owner||'/'||p.name,'avatar_url','')
             FROM forge_visible_projects($1) p
             WHERE strpos(lower(p.owner||'/'||p.name),lower($2))>0 OR strpos(lower(p.display_name),lower($2))>0
             ORDER BY p.api_id DESC LIMIT 5")
            .bind(&actor).bind(term).fetch_all(&app.db).await.map_err(internal)?;
        results.extend(projects);
    }
    Ok(Json(results))
}

pub(super) async fn results(Query(query): Query<Search>) -> Redirect {
    let section = if query.scope.as_deref() == Some("groups") {
        "groups"
    } else {
        "projects"
    };
    let filter = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("name", query.search.as_deref().unwrap_or_default())
        .finish();
    Redirect::to(&format!("/explore/{section}/active?{filter}"))
}
