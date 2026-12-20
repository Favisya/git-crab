//! GitLab CE projects/settings/repository and projects/settings/branch_rules.
mod forms;
mod view;

use super::{bad_request, repository};
use crate::{
    App,
    access::{Permission, WebResult, missing},
    protection::branches::{self, Change},
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{get, patch, post},
};
use serde::Deserialize;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/-/autocomplete/deploy_keys_with_owners.json",
            get(forms::deploy_keys),
        )
        .route("/{owner}/{project}/-/settings/repository", get(page))
        .route(
            "/{owner}/{project}/-/settings/repository/branch_rules",
            get(page),
        )
        .route(
            "/{owner}/{project}/-/protected_branches",
            post(forms::create_branch),
        )
        .route(
            "/{owner}/{project}/-/protected_branches/{key}",
            patch(forms::edit_branch).post(forms::remove_branch),
        )
        .route(
            "/{owner}/{project}/-/protected_tags",
            post(forms::create_tag),
        )
        .route(
            "/{owner}/{project}/-/protected_tags/{key}",
            patch(forms::edit_tag).post(forms::remove_tag),
        )
        .route(
            "/api/projects/{owner}/{project}/settings/branch-rules/{name}",
            patch(update_branch),
        )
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
    view::render(
        &app,
        &headers,
        &info,
        &repo,
        uri.path().ends_with("/branch_rules"),
    )
    .await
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
            keys: branches::DeployKeys::Add(Default::default()),
            target: None,
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
