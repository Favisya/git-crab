use super::{bad_request, repository, web_repository};
use crate::{
    App,
    access::{Permission, WebResult, missing},
    protection::branches::{self, Change},
    web::render_page,
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, patch},
};
use serde::Deserialize;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/{owner}/{project}/edit", get(general))
        .route("/{owner}/{project}/-/settings/repository", get(page))
        .route(
            "/{owner}/{project}/-/settings/repository/branch_rules",
            get(page),
        )
        .route(
            "/api/projects/{owner}/{project}/settings/branch-rules/{name}",
            patch(update_branch),
        )
        .route("/assets/settings/repository.js", get(script))
        .route("/assets/settings/repository.css", get(styles))
}

async fn general(
    State(app): State<App>,
    Path((owner, project)): Path<(String, String)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let (info, repo) = repository(&app, &headers, &format!("{owner}/{project}")).await?;
    if repo.permission < Permission::Maintain {
        return Err(missing());
    }
    Ok((
        [(header::CACHE_CONTROL, "private, no-store")],
        Redirect::temporary(&format!("/{}/{}?view=settings", info.owner, info.name)),
    )
        .into_response())
}

async fn page(
    State(app): State<App>,
    Path((owner, project)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> WebResult<Response> {
    let (info, repo) = repository(&app, &headers, &format!("{owner}/{project}")).await?;
    if repo.permission < Permission::Maintain {
        return Err(missing());
    }
    if owner != info.owner {
        let mut target = app.origin.clone();
        {
            let mut path = target
                .path_segments_mut()
                .map_err(|_| bad_request("Invalid origin"))?;
            path.clear().extend(info.owner.split('/')).extend([
                project.as_str(),
                "-",
                "settings",
                "repository",
            ]);
            if uri.path().ends_with("/branch_rules") {
                path.push("branch_rules");
            }
        }
        target.set_query(uri.query());
        return Ok(Redirect::temporary(target.as_str()).into_response());
    }
    Ok(render_page(&headers, web_repository::guest(&headers)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateBranch {
    push_access_level: Option<u8>,
    merge_access_level: Option<u8>,
    allow_force_push: Option<bool>,
}

// The public CE API models individual access entries by numeric ID. This endpoint
// updates the web form's single role under the same lock as hook policy changes.
async fn update_branch(
    State(app): State<App>,
    Path((owner, project, name)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(input): Json<UpdateBranch>,
) -> WebResult<StatusCode> {
    if input.push_access_level.is_none()
        && input.merge_access_level.is_none()
        && input.allow_force_push.is_none()
    {
        return Err(bad_request("No branch protection changes requested"));
    }
    let (_, repo) = repository(&app, &headers, &format!("{owner}/{project}")).await?;
    branches::change(
        &repo,
        name,
        Change::Edit {
            push: input.push_access_level,
            merge: input.merge_access_level,
            force: input.allow_force_push,
            deploy_key_ids: Default::default(),
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../web/settings/repository.js"),
    )
}
async fn styles() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("../../web/settings/repository.css"),
    )
}
