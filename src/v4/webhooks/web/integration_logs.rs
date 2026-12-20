use super::super::forms::{Delivery, deliveries};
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
fn service(param: &str) -> WebResult<&'static str> {
    match param {
        "jenkins" => Ok("jenkins"),
        "datadog" => Ok("datadog"),
        "packagist" => Ok("packagist"),
        "drone_ci" => Ok("drone-ci"),
        "buildkite" => Ok("buildkite"),
        "squash_tm" => Ok("squash-tm"),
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
    let services = history::services(&mut auth.tx, auth.project.id).await?;
    auth.tx.commit().await.map_err(internal)?;
    let view = View::new(&app, &headers, &auth.project, &auth.actor, &auth.session)?;
    let mut integrations = vec![];
    for (slug, spec) in catalog::settings() {
        let param = slug.replace('-', "_");
        let path = root(&app, &auth.project, &param)?;
        let service = services.iter().find(|row| row.slug == slug);
        integrations.push(serde_json::json!({
            "name":param,"title":spec.title,"description":settings::description(slug),
            "edit_path":format!("{path}/edit"),"icon":null,"active":service.is_some_and(|s|s.active),
            "configured":service.is_some(),"id":service.map(|s|s.id),"updated_at":service.map(|s|s.updated_at)
        }));
    }
    let body = format!(
        include_str!("../../../../web/integrations/index.html"),
        hooks = view.root,
        integrations = escape(&serde_json::json!(integrations).to_string())
    );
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
    let view = View::new(app, headers, &auth.project, &auth.actor, &auth.session)?;
    let root = escape(&root(app, &auth.project, param)?);
    let mut body = format!(
        include_str!("../../../../web/integrations/edit.html"),
        title = escape(title),
        initial = escape(
            &title
                .chars()
                .next()
                .unwrap_or_default()
                .to_uppercase()
                .to_string()
        )
    );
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
    let rows = events
        .iter()
        .take(PAGE_SIZE as usize)
        .map(|event| delivery(&root, slug, event).row())
        .collect();
    let links = query.links(&format!("{root}/edit"), events.len() > PAGE_SIZE as usize);
    body.push_str(&deliveries(rows, &links));
    view.render(title, "projects:settings:integrations:edit", &body)
        .await
}

fn delivery<'a>(root: &str, slug: &str, event: &'a history::Log) -> Delivery<'a> {
    Delivery {
        path: format!("{root}/hook_logs/{}", event.id),
        at: event.created_at,
        duration: event.execution_duration,
        status: &event.response_status,
        trigger: trigger(slug, &event.event_type),
        attempt: Some(event.attempt),
    }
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
    let slug = service(&param)?;
    let event = history::get(&mut auth.tx, auth.project.id, slug, event_id).await?;
    auth.tx.commit().await.map_err(internal)?;
    let view = View::new(&app, &headers, &auth.project, &auth.actor, &auth.session)?;
    let root = escape(&root(&app, &auth.project, &param)?);
    // history::get exposes only allowlisted metadata. Never render the replay
    // payload, integration settings, destination URL or transport headers.
    let body = delivery(&root, slug, &event).details(&view.token, &event.request_data, None, None);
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
    let slug = service(&param)?;
    let root = root(&app, &auth.project, &param)?;
    history::resend(&mut auth.tx, auth.project.id, slug, event_id, &auth.actor).await?;
    auth.tx.commit().await.map_err(internal)?;
    Ok(redirect(&format!("{root}/edit"), "resent"))
}
