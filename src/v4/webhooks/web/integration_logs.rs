use super::integration_settings as settings;
use super::{
    App, Fields, Form, HeaderMap, OriginalUri, PAGE_SIZE, PageQuery, Path, Project, Query,
    Response, Router, State, View, WebResult, authorized, escape, get, internal, missing,
    read_context, redirect, stock_shell, write_context,
};
use crate::v4::integrations::{self, catalog, history};
use axum::routing::post;
use std::fmt::Write as _;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/{owner}/{project}/-/settings/integrations", get(index))
        .route(
            "/{owner}/{project}/-/settings/integrations/{slug}",
            post(settings::change)
                .patch(settings::change)
                .put(settings::change)
                .delete(settings::change),
        )
        .route(
            "/{owner}/{project}/-/settings/integrations/{slug}/edit",
            get(edit),
        )
        .route(
            "/{owner}/{project}/-/settings/integrations/{slug}/hook_logs/{event}",
            get(details),
        )
        .route(
            "/{owner}/{project}/-/settings/integrations/{slug}/hook_logs/{event}/retry",
            post(retry),
        )
}

// CE's integration settings use the model's to_param. Two of these names
// differ from the REST slugs used to store and deliver the integration.
fn service(param: &str) -> WebResult<(&'static str, &'static str)> {
    match param {
        "jenkins" => Ok(("jenkins", "Jenkins")),
        "datadog" => Ok(("datadog", "Datadog")),
        "packagist" => Ok(("packagist", "Packagist")),
        "drone_ci" => Ok(("drone-ci", "Drone")),
        "buildkite" => Ok(("buildkite", "Buildkite")),
        "squash_tm" => Ok(("squash-tm", "Squash TM")),
        _ => Err(missing()),
    }
}

pub(super) fn root(app: &App, project: &Project, param: &str) -> WebResult<String> {
    let parts = project.owner.split('/').chain([
        project.name.as_str(),
        "-",
        "settings",
        "integrations",
        param,
    ]);
    Ok(stock_shell::with_path(&app.origin, parts)?
        .path()
        .to_owned())
}

fn trigger(slug: &str, event: &str) -> &'static str {
    // These integrations rely on the default ServiceHook#execute trigger.
    if matches!(slug, "drone-ci" | "packagist" | "buildkite") {
        return "Service Hook";
    }
    match event {
        "push" => "Push Hook",
        "tag_push" => "Tag Push Hook",
        "issue" | "confidential_issue" => "Issue Hook",
        "merge_request" => "Merge Request Hook",
        "note" => "Note Hook",
        "confidential_note" => "Confidential Note Hook",
        "pipeline" => "Pipeline Hook",
        "job" => "Job Hook",
        "archive_trace" => "Archive Trace Hook",
        _ => "Webhook",
    }
}

type IntegrationPath = (String, String, String);
type EventPath = (String, String, String, i64);

async fn index(
    State(app): State<App>,
    Path((owner, name)): Path<(String, String)>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> WebResult<Response> {
    let mut auth = match read_context(&app, &headers, &uri, &format!("{owner}/{name}")).await? {
        Ok(auth) => auth,
        Err(redirect) => return Ok(redirect),
    };
    let active = history::services(&mut auth.tx, auth.project.id).await?;
    auth.tx.commit().await.map_err(internal)?;
    let mut view = View::new(&app, &headers, &auth.project, &auth.actor, &auth.session)?;
    view.stock_form = false;
    let mut body =
        String::from(r#"<h1 class="gl-heading-1">Integrations</h1><h2>Active integrations</h2>"#);
    if active.is_empty() {
        body.push_str("<p>No active integrations.</p>");
    } else {
        body.push_str(r#"<table class="table"><thead><tr><th>Integration</th><th>Source</th><th>Delivery history</th></tr></thead><tbody>"#);
        for (slug, title, inherited) in &active {
            let param = slug.replace('-', "_");
            let path = escape(&root(&app, &auth.project, &param)?);
            let source = if *inherited { "Group" } else { "Project" };
            let history = if service(&param).is_ok() {
                format!(r#"<a href="{path}/edit#events">Recent events</a>"#)
            } else {
                String::from("—")
            };
            write!(
                body,
                r#"<tr><td><a href="{path}/edit">{}</a></td><td>{source}</td><td>{history}</td></tr>"#,
                escape(title)
            )
            .unwrap();
        }
        body.push_str("</tbody></table>");
    }
    body.push_str(r#"<h2 class="gl-heading-2">Add an integration</h2><table class="table gl-table gl-w-full"><thead><tr><th>Integration</th><th>Settings</th></tr></thead><tbody>"#);
    for (slug, spec) in catalog::settings() {
        if active.iter().any(|(s, _, _)| s == slug) {
            continue;
        }
        let param = slug.replace('-', "_");
        let path = escape(&root(&app, &auth.project, &param)?);
        let scope = if slug == "zentao" { "Group" } else { "Project" };
        write!(
            body,
            r#"<tr><td><a href="{path}/edit">{}</a></td><td>{scope}</td></tr>"#,
            escape(&spec.title)
        )
        .unwrap();
    }
    body.push_str("</tbody></table>");
    view.render(
        "Integrations",
        "projects:settings:integrations:index",
        &body,
    )
    .await
}

async fn edit(
    State(app): State<App>,
    Path((owner, name, param)): Path<IntegrationPath>,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<PageQuery>,
    headers: HeaderMap,
) -> WebResult<Response> {
    render_edit(
        &app,
        &headers,
        &uri,
        &format!("{owner}/{name}"),
        &param,
        &query,
        None,
    )
    .await
}

pub(super) async fn render_edit(
    app: &App,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    project: &str,
    param: &str,
    query: &PageQuery,
    error: Option<&str>,
) -> WebResult<Response> {
    let mut auth = match read_context(app, headers, uri, project).await? {
        Ok(auth) => auth,
        Err(redirect) => return Ok(redirect),
    };
    let (slug, spec) = settings::find(param)?;
    let title = &spec.title;
    let state = integrations::project_form(app, &mut auth.tx, auth.project.id, slug, spec).await?;
    let events = if service(param).is_ok() && state["active"] == true {
        history::list(
            &mut auth.tx,
            auth.project.id,
            slug,
            i64::from(query.page.max(1)),
        )
        .await?
    } else {
        Vec::new()
    };
    auth.tx.commit().await.map_err(internal)?;
    let mut view = View::new(app, headers, &auth.project, &auth.actor, &auth.session)?;
    view.stock_form = false;
    let root = escape(&root(app, &auth.project, param)?);
    let mut body = format!(r#"<h1 class="gl-heading-1">{}</h1>"#, escape(title));
    if let Some(reason) = error {
        write!(
            body,
            r#"<p class="gl-alert gl-alert-danger" role="alert">{}</p>"#,
            escape(reason)
        )
        .unwrap();
    } else if query.notice.as_deref() == Some("saved") {
        body.push_str(
            r#"<p class="gl-alert gl-alert-success" role="status">Integration settings saved.</p>"#,
        );
    } else if query.notice.as_deref() == Some("disabled") {
        body.push_str(
            r#"<p class="gl-alert gl-alert-success" role="status">Integration disabled.</p>"#,
        );
    }
    body.push_str(&settings::form(&view, &root, slug, spec, &state));
    if service(param).is_err() || state["active"] != true {
        return view
            .render(title, "projects:settings:integrations:edit", &body)
            .await;
    }
    if query.notice.as_deref() == Some("resent") {
        body.push_str(r#"<p class="gl-alert gl-alert-success" role="status">Request queued for delivery.</p>"#);
    }
    body.push_str(
        r#"<section id="events" class="settings-section"><h2 class="gl-heading-3">Recent events</h2>"#,
    );
    if events.is_empty() {
        body.push_str("<p>No webhook events</p>");
    } else {
        body.push_str(r#"<table class="gl-table gl-w-full"><thead><tr><th>Status</th><th>Trigger</th><th>Elapsed time</th><th>Request time</th><th>Attempt</th><th></th></tr></thead><tbody>"#);
        for event in events.iter().take(PAGE_SIZE as usize) {
            write!(body, r#"<tr><td>{}</td><td>{}</td><td>{:.2} sec</td><td>{}</td><td>Attempt {}</td><td><a href="{root}/hook_logs/{}">View details</a></td></tr>"#,
                escape(&event.response_status), trigger(slug, &event.event_type), event.execution_duration,
                event.created_at.format("%Y-%m-%d %H:%M:%S UTC"), event.attempt, event.id).unwrap();
        }
        body.push_str("</tbody></table>");
    }
    body.push_str(&query.links(&format!("{root}/edit"), events.len() > PAGE_SIZE as usize));
    body.push_str("</section>");
    view.render(title, "projects:settings:integrations:edit", &body)
        .await
}

async fn details(
    State(app): State<App>,
    Path((owner, name, param, event_id)): Path<EventPath>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> WebResult<Response> {
    let mut auth = match read_context(&app, &headers, &uri, &format!("{owner}/{name}")).await? {
        Ok(auth) => auth,
        Err(redirect) => return Ok(redirect),
    };
    let (slug, title) = service(&param)?;
    let event = history::get(&mut auth.tx, auth.project.id, slug, event_id).await?;
    auth.tx.commit().await.map_err(internal)?;
    let mut view = View::new(&app, &headers, &auth.project, &auth.actor, &auth.session)?;
    view.stock_form = false;
    let root = escape(&root(&app, &auth.project, &param)?);
    // history::get exposes only allowlisted metadata. Never render the replay
    // payload, integration settings, destination URL or transport headers.
    let metadata = serde_json::to_string_pretty(&event.request_data).map_err(internal)?;
    let body = format!(
        r#"<h1 class="gl-heading-1">Request details</h1><form action="{root}/hook_logs/{event_id}/retry" method="post">{}<button class="btn gl-button btn-confirm" type="submit">Resend Request</button> <a href="{root}/edit">Back to {title}</a></form><p>POST · {} · Attempt {}</p><p>Completed in {:.2} seconds ({})</p><hr><h2>Response</h2><p>{}</p><h2>Request</h2><p class="gl-text-subtle">Only request metadata is shown.</p><pre>{}</pre>"#,
        view.token_input(),
        trigger(slug, &event.event_type),
        event.attempt,
        event.execution_duration,
        event.created_at.format("%Y-%m-%d %H:%M:%S UTC"),
        escape(&event.response_status),
        escape(&metadata),
    );
    view.render(
        "Webhook logs",
        "projects:settings:integration_hook_logs:show",
        &body,
    )
    .await
}

async fn retry(
    State(app): State<App>,
    Path((owner, name, param, event_id)): Path<EventPath>,
    headers: HeaderMap,
    Form(fields): Form<Fields>,
) -> WebResult<Response> {
    let project = write_context(&app, &headers, &format!("{owner}/{name}"), &fields).await?;
    // write_context commits after checking CSRF. Authorize the same project
    // again by ID and hold membership and token locks until the enqueue commits.
    let mut auth = authorized(&app, &headers, &project.api_id.to_string()).await?;
    let (slug, _) = service(&param)?;
    let root = root(&app, &auth.project, &param)?;
    history::resend(&mut auth.tx, auth.project.id, slug, event_id, &auth.actor).await?;
    auth.tx.commit().await.map_err(internal)?;
    Ok(redirect(&format!("{root}/edit"), "resent"))
}
