//! Global built-in file templates imported from GitLab FOSS CE 19.6.2.
use super::Pagination;
use crate::{
    App,
    access::{WebResult, missing},
};
use axum::{
    Extension, Json, Router,
    extract::{OriginalUri, Path, Query, State},
    response::Response,
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::LazyLock;

#[derive(Deserialize, Serialize)]
struct Template {
    name: String,
    content: String,
}

fn parse(source: &'static str) -> Vec<Template> {
    serde_json::from_str(source).expect("valid built-in template catalogue")
}

static CI: LazyLock<Vec<Template>> = LazyLock::new(|| parse(include_str!("gitlab_ci_ymls.json")));
static DOCKER: LazyLock<Vec<Template>> = LazyLock::new(|| parse(include_str!("dockerfiles.json")));
static IGNORE: LazyLock<Vec<Template>> = LazyLock::new(|| parse(include_str!("gitignores.json")));

pub(super) fn routes() -> Router<App> {
    let mut routes = Router::new();
    for kind in ["gitlab_ci_ymls", "dockerfiles", "gitignores"] {
        routes = routes
            .route(
                &format!("/templates/{kind}"),
                get(list).layer(Extension(kind)),
            )
            .route(
                &format!("/templates/{kind}/{{name}}"),
                get(show).layer(Extension(kind)),
            );
    }
    routes
}

fn catalogue(kind: &str) -> WebResult<&'static [Template]> {
    match kind {
        "gitlab_ci_ymls" => Ok(&CI),
        "dockerfiles" => Ok(&DOCKER),
        "gitignores" => Ok(&IGNORE),
        _ => Err(missing()),
    }
}

async fn list(
    State(app): State<App>,
    Extension(kind): Extension<&'static str>,
    OriginalUri(uri): OriginalUri,
    Query(params): Query<Pagination>,
) -> WebResult<Response> {
    let page = params.validate()?;
    let available = catalogue(kind)?;
    // The global finder resolves SAST by name from Security/, while the list
    // walks only General, Pages, Verify and autodeploy.
    let items = available
        .iter()
        .filter(|t| !(kind == "gitlab_ci_ymls" && t.name == "SAST"))
        .map(|t| json!({"name":t.name,"key":t.name}))
        .collect::<Vec<_>>();
    let total = items.len() as u64;
    page.response(&app.origin, &uri, page.slice(items), total)
}

async fn show(
    Extension(kind): Extension<&'static str>,
    Path(name): Path<String>,
) -> WebResult<Json<&'static Template>> {
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(missing());
    }
    catalogue(kind)?
        .iter()
        .find(|template| template.name == name)
        .map(Json)
        .ok_or_else(missing)
}

pub(super) fn editor(project: i64) -> serde_json::Value {
    let items = |templates: &[Template]| {
        templates
            .iter()
            .filter(|t| t.name != "SAST")
            .map(|t| json!({"name":t.name,"key":t.name,"id":t.name,"project_id":project}))
            .collect::<Vec<_>>()
    };
    json!({"gitlab_ci_ymls":{"General":items(&CI)},"dockerfile_names":{"General":items(&DOCKER)},"gitignore_names":{"Languages":items(&IGNORE)},"licenses":{}})
}

pub(super) fn built_in(kind: &str, name: &str) -> Option<&'static str> {
    catalogue(kind)
        .ok()?
        .iter()
        .find(|t| t.name == name)
        .map(|t| t.content.as_str())
}
