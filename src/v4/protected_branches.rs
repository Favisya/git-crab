use super::{Pagination, bad_request, input::NestedInput, repository};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
    protection::branches::{self, Access, Change},
    repository::Repo,
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(super) fn level(value: u8) -> Value {
    let description = match value {
        0 => "No one",
        30 => "Developers + Maintainers",
        _ => "Maintainers",
    };
    json!({"access_level":value,"access_level_description":description})
}

fn body(name: &str, access: &Access, titles: &BTreeMap<i64, String>) -> Value {
    let mut push = Vec::new();
    if access.push_access_level != 0 || access.deploy_key_ids.is_empty() {
        push.push(level(access.push_access_level));
    }
    for key in &access.deploy_key_ids {
        if let Some(title) = titles.get(key) {
            push.push(json!({
                "id": key, "access_level": 40, "access_level_description": title,
                "deploy_key_id": key,
            }));
        }
    }
    json!({"name":name,"push_access_levels":push,"merge_access_levels":[level(access.merge_access_level)],"allow_force_push":access.allow_force_push})
}

async fn deploy_titles<'a>(
    app: &App,
    access: impl IntoIterator<Item = &'a Access>,
) -> WebResult<BTreeMap<i64, String>> {
    let ids = access
        .into_iter()
        .flat_map(|access| access.deploy_key_ids.iter().copied())
        .collect::<BTreeSet<_>>();
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids: Vec<_> = ids.into_iter().collect();
    let rows = sqlx::query_as("SELECT api_id,title FROM ssh_keys WHERE deploy AND api_id=ANY($1)")
        .bind(ids)
        .fetch_all(&app.db)
        .await
        .map_err(internal)?;
    Ok(rows.into_iter().collect())
}

#[derive(Deserialize)]
struct PushAccess {
    deploy_key_id: Option<i64>,
}

fn deploy_ids(input: Vec<PushAccess>) -> WebResult<BTreeSet<i64>> {
    let mut ids = BTreeSet::new();
    for key in input.into_iter().filter_map(|row| row.deploy_key_id) {
        if !ids.insert(key) {
            return Err(WebError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Push access levels deploy key has already been taken",
            ));
        }
    }
    Ok(ids)
}

#[derive(sqlx::FromRow)]
pub(super) struct BranchKey {
    pub id: i64,
    pub title: String,
    pub fingerprint: String,
    pub user_id: i64,
    pub username: String,
    pub name: String,
}

pub(super) async fn available_keys(
    app: &App,
    repo: &Repo,
    search: &str,
) -> WebResult<Vec<BranchKey>> {
    if repo.permission < Permission::Maintain {
        return Err(missing());
    }
    sqlx::query_as(
        "SELECT k.api_id id,k.title,k.fingerprint,a.api_id user_id,a.username,
                coalesce(a.display_name,a.username) AS name
         FROM project_deploy_keys g JOIN ssh_keys k ON k.id=g.key_id
         JOIN accounts a ON a.username=k.username
         WHERE g.project_id=$1 AND g.can_push AND k.deploy
         AND (k.expires_at IS NULL OR k.expires_at>clock_timestamp())
         AND EXISTS (SELECT FROM project_access m WHERE m.id=g.project_id AND m.actor=k.username)
         AND strpos(lower(k.title),lower($2))>0 ORDER BY k.api_id LIMIT 20",
    )
    .bind(repo.id)
    .bind(search)
    .fetch_all(&app.db)
    .await
    .map_err(internal)
}

pub(super) async fn validate_deploy_keys(
    app: &App,
    repo: &Repo,
    ids: &BTreeSet<i64>,
) -> WebResult<Option<Transaction<'static, Postgres>>> {
    if ids.is_empty() {
        return Ok(None);
    }
    let mut tx = app.db.begin().await.map_err(internal)?;
    let granted =
        crate::push_access::lock_membership(&mut tx, repo.id, &repo.actor, repo.permission).await?;
    if granted < Permission::Maintain {
        return Err(super::issues::forbidden());
    }
    super::lifecycle::writable(&mut tx, repo.id).await?;
    let ids: Vec<_> = ids.iter().copied().collect();
    let keys: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM ssh_keys WHERE deploy AND api_id=ANY($1)
         AND (expires_at IS NULL OR expires_at>clock_timestamp())
         ORDER BY api_id FOR SHARE",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let grants: Vec<Uuid> = sqlx::query_scalar(
        "SELECT g.key_id FROM project_deploy_keys g
         JOIN ssh_keys k ON k.id=g.key_id
         WHERE g.project_id=$1 AND g.key_id=ANY($2) AND g.can_push
         AND EXISTS(SELECT FROM project_access a WHERE a.id=g.project_id AND a.actor=k.username)
         FOR SHARE OF g",
    )
    .bind(repo.id)
    .bind(keys)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    if grants.len() != ids.len() {
        return Err(WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Deploy key requires active write access and a creator who is a project member",
        ));
    }
    Ok(Some(tx))
}

#[derive(Deserialize)]
pub(super) struct Search {
    #[serde(flatten)]
    pagination: Pagination,
    search: Option<String>,
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<Search>,
) -> WebResult<Response> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let page = query.pagination.validate()?;
    let rules: Vec<_> = branches::list(&repo)
        .await?
        .into_iter()
        .filter(|(name, _)| query.search.as_ref().is_none_or(|s| name.contains(s)))
        .collect();
    let total = rules.len() as u64;
    let rules = page.slice(rules);
    let titles = deploy_titles(&app, rules.iter().map(|(_, access)| access)).await?;
    let rows = rules
        .into_iter()
        .map(|(name, access)| body(&name, &access, &titles))
        .collect();
    page.response(&app.origin, &uri, rows, total)
}
pub(super) async fn get(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
) -> WebResult<Json<Value>> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let rules = branches::list(&repo).await?;
    let access = rules.get(&name).ok_or_else(missing)?;
    let titles = deploy_titles(&app, [access]).await?;
    Ok(Json(body(&name, access, &titles)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct New {
    name: String,
    push_access_level: Option<u8>,
    merge_access_level: Option<u8>,
    #[serde(default)]
    allowed_to_push: Vec<PushAccess>,
    #[serde(default)]
    allow_force_push: bool,
}

pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    NestedInput(data): NestedInput<New>,
) -> WebResult<(StatusCode, Json<Value>)> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let deploy_key_ids = deploy_ids(data.allowed_to_push)?;
    let tx = validate_deploy_keys(&app, &repo, &deploy_key_ids).await?;
    let access = Access {
        push_access_level: data
            .push_access_level
            .unwrap_or(if deploy_key_ids.is_empty() { 40 } else { 0 }),
        merge_access_level: data.merge_access_level.unwrap_or(40),
        allow_force_push: data.allow_force_push,
        deploy_key_ids,
    };
    let updated = branches::change(&repo, data.name.clone(), Change::Create(access))
        .await?
        .ok_or_else(|| bad_request("Branch rule is missing"))?;
    if let Some(tx) = tx {
        tx.commit().await.map_err(internal)?;
    }
    let titles = deploy_titles(&app, [&updated]).await?;
    Ok((
        StatusCode::CREATED,
        Json(body(&data.name, &updated, &titles)),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    allow_force_push: Option<bool>,
    #[serde(default)]
    allowed_to_push: Vec<PushAccess>,
}

pub(super) async fn edit(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
    NestedInput(data): NestedInput<Edit>,
) -> WebResult<Json<Value>> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    let deploy_key_ids = deploy_ids(data.allowed_to_push)?;
    let tx = validate_deploy_keys(&app, &repo, &deploy_key_ids).await?;
    let updated = branches::change(
        &repo,
        name.clone(),
        Change::Edit {
            push: None,
            merge: None,
            force: data.allow_force_push,
            keys: branches::DeployKeys::Add(deploy_key_ids),
            target: None,
        },
    )
    .await?
    .ok_or_else(|| bad_request("Branch rule is missing"))?;
    if let Some(tx) = tx {
        tx.commit().await.map_err(internal)?;
    }
    let titles = deploy_titles(&app, [&updated]).await?;
    Ok(Json(body(&name, &updated, &titles)))
}

pub(super) async fn delete(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
) -> WebResult<StatusCode> {
    let (_, repo) = repository(&app, &headers, &id).await?;
    branches::change(
        &repo,
        name,
        Change::Remove {
            require_existing: true,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
