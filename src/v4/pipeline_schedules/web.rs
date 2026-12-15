use super::{WORKER_CRON, issues, load, pipeline_create, qualified_ref, read_lease, timezone};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    web::{auxiliary_page, escape, repository_login},
};
use axum::{
    Router,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, Method, Uri},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use serde_json::json;

const ASSETS: &str = concat!(
    r#"<link rel="stylesheet" href="/assets/gitlab-ui/style.css">"#,
    r#"<script type="module" src="/assets/gitlab-ui/pipeline-schedules.js"></script>"#,
);

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/{owner}/{project}/-/pipeline_schedules", get(index))
        .route("/{owner}/{project}/-/pipeline_schedules/new", get(new))
        .route(
            "/{owner}/{project}/-/pipeline_schedules/{number}/edit",
            get(edit),
        )
}

enum Page {
    Index,
    New,
    Edit(i64),
}

async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    show(&app, &headers, &owner, &project, &uri, Page::Index).await
}

async fn new(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    show(&app, &headers, &owner, &project, &uri, Page::New).await
}

async fn edit(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, project, number)): Path<(String, String, i64)>,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    show(&app, &headers, &owner, &project, &uri, Page::Edit(number)).await
}

async fn show(
    app: &App,
    headers: &HeaderMap,
    owner: &str,
    name: &str,
    uri: &Uri,
    page: Page,
) -> WebResult<Response> {
    let requested = format!("{owner}/{name}");
    let (ctx, mut tx) = match read_lease(app, headers, &requested).await {
        Ok(context) => context,
        Err(error) => return repository_login(app, headers, &Method::GET, uri, error),
    };
    if ctx.permission < Permission::Read {
        return Err(missing());
    }
    let project_path = format!("{}/{}", ctx.project.owner, ctx.project.name);
    let schedules_path = format!("/{project_path}/-/pipeline_schedules");
    if project_path != requested {
        let mut url = match page {
            Page::Index => schedules_path,
            Page::New => format!("{schedules_path}/new"),
            Page::Edit(id) => format!("{schedules_path}/{id}/edit"),
        };
        if let Some(query) = uri.query() {
            url.push('?');
            url.push_str(query);
        }
        return Ok(Redirect::temporary(&url).into_response());
    }
    let mut data =
        json!({"projectPath": project_path, "projectId": ctx.project.api_id.to_string()});
    let (title, heading, selector) = match page {
        Page::Index => {
            data["mode"] = json!("index");
            data["pipelinesPath"] = json!(format!("/{project_path}/-/pipelines"));
            data["newSchedulePath"] = json!(format!("{schedules_path}/new"));
            ("Pipeline Schedules", "", "pipeline-schedules-app")
        }
        Page::New | Page::Edit(_) => {
            let policy =
                pipeline_create::creation_policy(&mut *tx, ctx.project.id, ctx.permission).await?;
            let edit = if let Page::Edit(id) = page {
                let schedule = load(&mut *tx, ctx.project.id, id, false).await?;
                let (_, repo) =
                    crate::v4::open_repository(app, ctx.actor.clone(), ctx.project.clone())?;
                let (name, tag) =
                    qualified_ref(&schedule.reference).unwrap_or((&schedule.reference, false));
                if schedule.owner != ctx.actor
                    || !pipeline_create::ref_allowed(&repo, name, tag, ctx.permission).await?
                {
                    return Err(issues::forbidden());
                }
                Some(id.to_string())
            } else {
                None
            };
            data["mode"] = json!(if edit.is_some() { "edit" } else { "new" });
            data["scheduleId"] = json!(edit);
            data["defaultBranch"] = json!(ctx.project.default_branch);
            data["schedulesPath"] = json!(schedules_path);
            data["settingsLink"] = json!(format!("/{project_path}/-/settings/ci_cd"));
            data["dailyLimit"] = json!("");
            data["workerCronExpression"] = json!(WORKER_CRON);
            data["canSetPipelineVariables"] = json!(policy.allows(ctx.permission));
            data["timezoneData"] = json!(timezone::choices());
            if edit.is_some() {
                (
                    "Edit Pipeline Schedule",
                    "Edit scheduled pipeline",
                    "pipeline-schedules-form-edit",
                )
            } else {
                (
                    "New Pipeline Schedule",
                    "Schedule a new pipeline",
                    "pipeline-schedules-form-new",
                )
            }
        }
    };
    tx.commit().await.map_err(internal)?;
    let heading = if heading.is_empty() {
        String::new()
    } else {
        format!(
            r#"<header class="gl-mt-2 gl-mb-5"><h1 class="gl-heading-1 !gl-m-0" data-testid="page-heading">{heading}</h1></header>"#
        )
    };
    let content = format!(
        include_str!("../../../web/pipeline_schedules.html"),
        heading = heading,
        selector = selector,
        data = escape(&data.to_string()),
    );
    Ok(auxiliary_page(headers, title, &content, false, ASSETS))
}
