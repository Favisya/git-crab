use super::{WORKER_CRON, issues, load, pipeline_create, qualified_ref, read_lease, timezone};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    sessions::page_locale,
    v4::web_repository::stock_shell,
    web::{escape, repository_login},
};
use axum::{
    Router,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, Method, Uri},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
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
    let path = escape(&project_path);
    let project_id = ctx.project.api_id;
    let (action, title, body) = match page {
        Page::Index => (
            "index",
            "Pipeline Schedules",
            format!(
                include_str!("../../../web/pipeline_schedules_index.html"),
                path = path,
                project_id = project_id,
            ),
        ),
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
            let (action, title, heading) = if edit.is_some() {
                ("edit", "Edit Pipeline Schedule", "Edit scheduled pipeline")
            } else {
                ("new", "New Pipeline Schedule", "Schedule a new pipeline")
            };
            let body = format!(
                include_str!("../../../web/pipeline_schedules.html"),
                action = action,
                heading = heading,
                path = path,
                project_id = project_id,
                branch = escape(&ctx.project.default_branch),
                zones = escape(&serde_json::to_string(&timezone::choices()).map_err(internal)?),
                cron = WORKER_CRON,
                allow_variables = policy.allows(ctx.permission),
                schedule = edit
                    .map(|id| format!(r#" data-schedule-id="{id}""#))
                    .unwrap_or_default(),
            );
            (action, title, body)
        }
    };
    tx.commit().await.map_err(internal)?;
    let assets = stock_shell::scripts(&[&format!("pages.projects.pipeline_schedules.{action}")]);
    stock_shell::render(
        app,
        &ctx.project,
        &ctx.actor,
        stock_shell::Page {
            lang: page_locale(headers),
            active: "pipeline_schedules",
            body: &body,
            assets: &assets,
            id: &format!("projects:pipeline_schedules:{action}"),
            type_id: &match page {
                Page::Edit(id) => id.to_string(),
                _ => String::new(),
            },
            title,
            reference: None,
            globals: None,
        },
    )
    .await
}
