use super::{App, Change, WebResult, bad_request, branches, repository};
use crate::{
    access::{WebError, missing},
    protection::tags,
    repository::Repo,
    sessions::same_origin,
    v4::protected_branches::available_keys,
};
use axum::{
    Form, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Redirect,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(super) struct DeployQuery {
    project_id: i64,
    #[serde(default)]
    search: String,
}

pub(super) async fn deploy_keys(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<DeployQuery>,
) -> WebResult<Json<Vec<Value>>> {
    let (_, repo) = repository(&app, &headers, &query.project_id.to_string()).await?;
    let keys = available_keys(&app, &repo, &query.search)
        .await?
        .into_iter()
        .map(|key| {
            json!({
                "id":key.id,"title":key.title,"fingerprint":key.fingerprint,
                "owner":{
                    "name":key.name,
                    "username":key.username,
                    "avatar_url":format!("/api/v4/users/{}/avatar",key.user_id)
                }
            })
        })
        .collect();
    Ok(Json(keys))
}

pub(super) fn key(name: &str) -> String {
    URL_SAFE_NO_PAD.encode(name)
}

fn rule_name(key: &str) -> WebResult<String> {
    String::from_utf8(URL_SAFE_NO_PAD.decode(key).map_err(|_| missing())?).map_err(|_| missing())
}

async fn authorized(app: &App, headers: &HeaderMap, owner: &str, project: &str) -> WebResult<Repo> {
    if !same_origin(app, headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    Ok(repository(app, headers, &format!("{owner}/{project}"))
        .await?
        .1)
}

#[derive(Deserialize)]
struct Role {
    access_level: u8,
    #[serde(default, rename = "_destroy")]
    removed: bool,
}

fn role(items: Vec<Role>) -> WebResult<u8> {
    let mut selected = items
        .into_iter()
        .filter(|item| !item.removed)
        .map(|item| item.access_level);
    match (selected.next(), selected.next()) {
        (Some(level @ (0 | 30 | 40)), None) => Ok(level),
        _ => Err(bad_request("Select one supported role")),
    }
}

pub(super) fn items(level: u8) -> Value {
    json!([{"id":1,"type":"role","access_level":level}])
}

#[derive(Deserialize)]
pub(super) struct BranchForm {
    protected_branch: Branch,
}
#[derive(Deserialize)]
struct Branch {
    name: Option<String>,
    push_access_levels_attributes: Option<Vec<Role>>,
    merge_access_levels_attributes: Option<Vec<Role>>,
    allow_force_push: Option<bool>,
}
#[derive(Deserialize)]
pub(super) struct TagForm {
    protected_tag: Tag,
}
#[derive(Deserialize)]
struct Tag {
    name: Option<String>,
    create_access_levels_attributes: Vec<Role>,
}

pub(super) async fn create_branch(
    State(app): State<App>,
    Path((owner, project)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<BranchForm>,
) -> WebResult<StatusCode> {
    let repo = authorized(&app, &headers, &owner, &project).await?;
    let b = input.protected_branch;
    let access = branches::Access {
        push_access_level: role(b.push_access_levels_attributes.unwrap_or_default())?,
        merge_access_level: role(b.merge_access_levels_attributes.unwrap_or_default())?,
        allow_force_push: b.allow_force_push.unwrap_or(false),
        deploy_key_ids: Default::default(),
    };
    branches::change(
        &repo,
        b.name.ok_or_else(|| bad_request("Missing branch"))?,
        Change::Create(access),
    )
    .await?;
    Ok(StatusCode::CREATED)
}
pub(super) async fn edit_branch(
    State(app): State<App>,
    Path((owner, project, key)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(input): Json<BranchForm>,
) -> WebResult<Json<Value>> {
    let repo = authorized(&app, &headers, &owner, &project).await?;
    let b = input.protected_branch;
    let access = branches::change(
        &repo,
        rule_name(&key)?,
        Change::Edit {
            push: b.push_access_levels_attributes.map(role).transpose()?,
            merge: b.merge_access_levels_attributes.map(role).transpose()?,
            force: b.allow_force_push,
            keys: branches::DeployKeys::Add(Default::default()),
            target: None,
        },
    )
    .await?
    .ok_or_else(missing)?;
    Ok(Json(
        json!({"push_access_levels":items(access.push_access_level),"merge_access_levels":items(access.merge_access_level)}),
    ))
}
pub(super) async fn create_tag(
    State(app): State<App>,
    Path((owner, project)): Path<(String, String)>,
    headers: HeaderMap,
    Json(input): Json<TagForm>,
) -> WebResult<StatusCode> {
    let repo = authorized(&app, &headers, &owner, &project).await?;
    let t = input.protected_tag;
    tags::change(
        &repo,
        t.name.ok_or_else(|| bad_request("Missing tag"))?,
        Some(role(t.create_access_levels_attributes)?),
    )
    .await?;
    Ok(StatusCode::CREATED)
}
pub(super) async fn edit_tag(
    State(app): State<App>,
    Path((owner, project, key)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(input): Json<TagForm>,
) -> WebResult<Json<Value>> {
    let repo = authorized(&app, &headers, &owner, &project).await?;
    let level = role(input.protected_tag.create_access_levels_attributes)?;
    tags::change_level(&repo, rule_name(&key)?, level).await?;
    Ok(Json(json!({"create_access_levels":items(level)})))
}

#[derive(Deserialize)]
pub(super) struct Delete {
    _method: String,
}
impl Delete {
    fn validate(&self) -> WebResult<()> {
        if self._method.eq_ignore_ascii_case("delete") {
            Ok(())
        } else {
            Err(WebError(StatusCode::METHOD_NOT_ALLOWED, "Expected DELETE"))
        }
    }
}
pub(super) async fn remove_branch(
    State(app): State<App>,
    Path((owner, project, key)): Path<(String, String, String)>,
    headers: HeaderMap,
    Form(method): Form<Delete>,
) -> WebResult<Redirect> {
    method.validate()?;
    let repo = authorized(&app, &headers, &owner, &project).await?;
    branches::change(
        &repo,
        rule_name(&key)?,
        Change::Remove {
            require_existing: true,
        },
    )
    .await?;
    Ok(Redirect::to(&format!(
        "/{owner}/{project}/-/settings/repository#js-protected-branches-settings"
    )))
}
pub(super) async fn remove_tag(
    State(app): State<App>,
    Path((owner, project, key)): Path<(String, String, String)>,
    headers: HeaderMap,
    Form(method): Form<Delete>,
) -> WebResult<Redirect> {
    method.validate()?;
    let repo = authorized(&app, &headers, &owner, &project).await?;
    tags::change(&repo, rule_name(&key)?, None).await?;
    Ok(Redirect::to(&format!(
        "/{owner}/{project}/-/settings/repository#js-protected-tags-settings"
    )))
}
