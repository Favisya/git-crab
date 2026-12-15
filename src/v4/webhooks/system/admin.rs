use super::{Changes, Hook, add_hook, get_hook, rate_limit, remove_hook, send};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    sessions::{authenticate_browser, redirect_to_login, same_origin},
    v4::{admin_accounts::admin_transaction, bad_request},
    web::{accepts_html, auxiliary_page, escape},
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, OriginalUri, Path, Query, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use ring::hmac;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, Postgres, Transaction};
use std::{collections::BTreeMap, fmt::Write as _};
use uuid::Uuid;

const ROOT: &str = "/admin/hooks";
const SECRET_MASK: &str = "************";
const TOGGLES: &[(&str, &str, bool)] = &[
    ("push_events", "Push events", false),
    ("tag_push_events", "Tag push events", false),
    ("merge_requests_events", "Merge request events", false),
    ("repository_update_events", "Repository update events", true),
    ("enable_ssl_verification", "Enable SSL verification", true),
];

enum Failure {
    Web(WebError),
    SignIn(Box<Response>),
}

impl From<WebError> for Failure {
    fn from(error: WebError) -> Self {
        Self::Web(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Web(error) => error.into_response(),
            Self::SignIn(response) => *response,
        }
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(ROOT, get(index).post(create))
        .route(
            "/admin/hooks/{hook}",
            post(change).patch(change).put(change).delete(change),
        )
        .route("/admin/hooks/{hook}/edit", get(history))
        .route("/admin/hooks/{hook}/hook_logs/{event}", get(details))
        .route("/admin/hooks/{hook}/hook_logs/{event}/retry", post(retry))
        .layer(DefaultBodyLimit::max(32 * 1024))
}

async fn admin(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<(String, [u8; 32], Transaction<'static, Postgres>), Failure> {
    let (actor, digest) = authenticate_browser(&app.db, headers)
        .await
        .map_err(|error| {
            if error.0 == StatusCode::UNAUTHORIZED && accepts_html(headers) {
                Failure::SignIn(Box::new(redirect_to_login(app, uri)))
            } else {
                Failure::Web(error)
            }
        })?;
    let tx = admin_transaction(app, headers).await.map_err(|error| {
        if error.0 == StatusCode::FORBIDDEN {
            Failure::Web(missing())
        } else {
            Failure::Web(error)
        }
    })?;
    Ok((actor, digest, tx))
}

async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(notice): Query<Notice>,
) -> Result<Response, Failure> {
    let (_, digest, mut tx) = admin(&app, &headers, &uri).await?;
    let hooks: Vec<Hook> =
        sqlx::query_as("SELECT * FROM system_webhooks ORDER BY id DESC LIMIT 100")
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let mut body = format!("<h1>System hooks</h1>{}<ul>", notice.html());
    for hook in hooks {
        write!(
            &mut body,
            r#"<li>{} <a href="/admin/hooks/{}/edit">Edit</a></li>"#,
            escape(hook.name.as_deref().unwrap_or(&hook.url)),
            hook.id
        )
        .expect("string write");
    }
    body.push_str("</ul>");
    body.push_str("<details><summary>Add new webhook</summary>");
    body.push_str(&hook_form(None, &digest));
    body.push_str("</details>");
    Ok(auxiliary_page(&headers, "System hooks", &body, false, ""))
}

async fn history(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<i64>,
    Query(notice): Query<Notice>,
) -> Result<Response, Failure> {
    let (_, digest, mut tx) = admin(&app, &headers, &uri).await?;
    let hook = get_hook(&mut tx, id, false).await?;
    let events: Vec<(i64, DateTime<Utc>, String, Option<String>)> = sqlx::query_as(
        "SELECT id,created_at,response_status,coalesce(request_data->>'event_name',request_data->>'object_kind')
         FROM system_webhook_events WHERE hook_id=$1 ORDER BY id DESC LIMIT 100",
    ).bind(id).fetch_all(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let mut body = format!(
        r#"<a href="/admin/hooks">System hooks</a><h1>Edit system hook</h1>{}
        {}<h2>Recent events</h2><table><thead><tr><th>Event</th><th>Status</th><th>Time</th>
        <th>Details</th></tr></thead><tbody>"#,
        notice.html(),
        hook_form(Some(&hook), &digest)
    );
    for (event, at, status, kind) in events {
        write!(
            &mut body,
            r#"<tr><td>{}</td><td>{}</td><td>{}</td>
            <td><a href="/admin/hooks/{id}/hook_logs/{event}">View details</a></td></tr>"#,
            escape(kind.as_deref().unwrap_or("System Hook")),
            escape(&status),
            at.to_rfc3339()
        )
        .expect("string write");
    }
    body.push_str("</tbody></table>");
    Ok(auxiliary_page(&headers, "Recent events", &body, false, ""))
}

fn hook_form(hook: Option<&Hook>, digest: &[u8; 32]) -> String {
    let path = hook.map_or_else(|| ROOT.to_owned(), |hook| format!("{ROOT}/{}", hook.id));
    let token = csrf_token(digest, &format!("POST {path}"));
    let label = if hook.is_some() {
        "Save changes"
    } else {
        "Add webhook"
    };
    let mut html = format!(
        r#"<form class="js-webhook-form" action="{path}" method="post">
        <input type="hidden" name="authenticity_token" value="{token}">"#
    );
    let secret = |present| if present { SECRET_MASK } else { "" };
    let fields = [
        (
            "url",
            "URL",
            "url",
            hook.map(|hook| hook.url.as_str()).unwrap_or_default(),
            " required",
        ),
        (
            "name",
            "Name",
            "text",
            hook.and_then(|hook| hook.name.as_deref())
                .unwrap_or_default(),
            "",
        ),
        (
            "description",
            "Description",
            "text",
            hook.and_then(|hook| hook.description.as_deref())
                .unwrap_or_default(),
            "",
        ),
        (
            "token",
            "Secret token",
            "password",
            secret(hook.is_some_and(|hook| hook.encrypted_token.is_some())),
            " autocomplete=\"new-password\"",
        ),
        (
            "signing_token",
            "Signing token",
            "password",
            secret(hook.is_some_and(|hook| hook.encrypted_signing_token.is_some())),
            " autocomplete=\"new-password\"",
        ),
        (
            "push_events_branch_filter",
            "Branch filter",
            "text",
            hook.and_then(|hook| hook.push_events_branch_filter.as_deref())
                .unwrap_or_default(),
            "",
        ),
    ];
    for (field, title, kind, value, attributes) in fields {
        write!(&mut html, r#"<p><label>{title}
            <input class="form-control" type="{kind}" name="hook[{field}]" value="{}"{attributes}></label></p>"#,
            escape(value)).expect("string write");
    }
    html.push_str(
        r#"<p><label>Branch filter strategy <select name="hook[branch_filter_strategy]">"#,
    );
    let current = hook
        .map(|hook| hook.branch_filter_strategy.as_str())
        .unwrap_or("wildcard");
    for (strategy, title) in [
        ("all_branches", "All branches"),
        ("wildcard", "Wildcard pattern"),
        ("regex", "Regular expression"),
    ] {
        let selected = if strategy == current { " selected" } else { "" };
        write!(
            &mut html,
            "<option value=\"{strategy}\"{selected}>{title}</option>"
        )
        .expect("string write");
    }
    html.push_str("</select></label></p><fieldset><legend>Trigger</legend>");
    let configured = hook.map(|hook| {
        [
            hook.push_events,
            hook.tag_push_events,
            hook.merge_requests_events,
            hook.repository_update_events,
            hook.enable_ssl_verification,
        ]
    });
    for (index, (field, title, default)) in TOGGLES.iter().enumerate() {
        let checked = if configured.map_or(*default, |flags| flags[index]) {
            " checked"
        } else {
            ""
        };
        write!(
            &mut html,
            r#"<p><input type="hidden" name="hook[{field}]" value="0"><label>
            <input type="checkbox" name="hook[{field}]" value="1"{checked}> {title}</label></p>"#
        )
        .expect("string write");
    }
    write!(
        &mut html,
        r#"</fieldset><button type="submit">{label}</button></form>"#
    )
    .expect("string write");
    if hook.is_some() {
        let delete = csrf_token(digest, &format!("DELETE {path}"));
        write!(
            &mut html,
            r#"<form action="{path}" method="post">
            <input type="hidden" name="_method" value="delete">
            <input type="hidden" name="authenticity_token" value="{delete}">
            <button type="submit" aria-label="Delete webhook">Delete</button></form>"#
        )
        .expect("string write");
    }
    html
}

type Fields = BTreeMap<String, String>;

fn form_changes(fields: &Fields, existing: bool) -> WebResult<Changes> {
    let mut input = serde_json::Map::new();
    for (key, value) in fields {
        let Some(field) = key
            .strip_prefix("hook[")
            .and_then(|key| key.strip_suffix(']'))
        else {
            continue;
        };
        let value = match field {
            "url"
            | "name"
            | "description"
            | "branch_filter_strategy"
            | "push_events_branch_filter" => json!(value),
            "token" | "signing_token" if existing && value == SECRET_MASK => continue,
            "token" | "signing_token" => json!((!value.is_empty()).then_some(value)),
            name if TOGGLES.iter().any(|(field, _, _)| *field == name) => json!(
                super::super::event_choice(&json!(value))
                    .ok_or_else(|| bad_request("Invalid webhook setting"))?
            ),
            _ if value.is_empty() => continue,
            _ => return Err(bad_request("Unsupported webhook setting")),
        };
        input.insert(field.to_owned(), value);
    }
    serde_json::from_value(Value::Object(input)).map_err(|_| bad_request("Invalid webhook form"))
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Form(fields): Form<Vec<(String, String)>>,
) -> Result<Response, Failure> {
    let (actor, digest, mut tx) = admin(&app, &headers, &uri).await?;
    let fields: Fields = fields.into_iter().collect();
    validate_form(
        &app,
        &headers,
        &digest,
        "POST /admin/hooks",
        fields.get("authenticity_token").map(String::as_str),
    )?;
    let changes = form_changes(&fields, false)?;
    add_hook(&app, &mut tx, &actor, changes).await?;
    tx.commit().await.map_err(internal)?;
    Ok(redirect(format!("{ROOT}?notice=created")))
}

async fn change(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<i64>,
    method: Method,
    Form(fields): Form<Vec<(String, String)>>,
) -> Result<Response, Failure> {
    let (_, digest, mut tx) = admin(&app, &headers, &uri).await?;
    let fields: Fields = fields.into_iter().collect();
    let delete =
        method == Method::DELETE || fields.get("_method").is_some_and(|verb| verb == "delete");
    let verb = if delete { "DELETE" } else { "POST" };
    validate_form(
        &app,
        &headers,
        &digest,
        &format!("{verb} {ROOT}/{id}"),
        fields.get("authenticity_token").map(String::as_str),
    )?;
    let location = if delete {
        remove_hook(&mut tx, id).await?;
        format!("{ROOT}?notice=deleted")
    } else {
        let changes = form_changes(&fields, true)?;
        get_hook(&mut tx, id, true)
            .await?
            .save(&app, &mut tx, changes)
            .await?;
        format!("{ROOT}/{id}/edit?notice=updated")
    };
    tx.commit().await.map_err(internal)?;
    Ok(redirect(location))
}

#[derive(FromRow)]
struct Saved {
    event_id: Uuid,
    request_headers: Value,
    request_data: Value,
    response_status: String,
    response_body: String,
    response_headers: Value,
    url: String,
}

async fn saved(db: &mut PgConnection, hook: i64, event: i64) -> WebResult<Saved> {
    sqlx::query_as("SELECT event_id,request_headers,request_data,response_status,response_body,response_headers,url
        FROM system_webhook_events WHERE hook_id=$1 AND id=$2")
        .bind(hook).bind(event).fetch_optional(db).await.map_err(internal)?.ok_or_else(missing)
}

fn csrf_key(session: &[u8; 32]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, session)
}

fn csrf_message(hook: i64, event: i64) -> String {
    format!("POST /admin/hooks/{hook}/hook_logs/{event}/retry")
}

fn csrf_token(session: &[u8; 32], action: &str) -> String {
    URL_SAFE_NO_PAD.encode(hmac::sign(&csrf_key(session), action.as_bytes()).as_ref())
}

fn validate_form(
    app: &App,
    headers: &HeaderMap,
    session: &[u8; 32],
    action: &str,
    token: Option<&str>,
) -> WebResult<()> {
    let valid = token
        .filter(|token| token.len() == 43)
        .and_then(|token| URL_SAFE_NO_PAD.decode(token).ok())
        .is_some_and(|tag| hmac::verify(&csrf_key(session), action.as_bytes(), &tag).is_ok());
    if !same_origin(app, headers) || !valid {
        return Err(WebError(StatusCode::FORBIDDEN, "Invalid webhook form"));
    }
    Ok(())
}

#[derive(Deserialize)]
struct Notice {
    notice: Option<String>,
}

impl Notice {
    fn html(&self) -> &'static str {
        match self.notice.as_deref() {
            Some("changed_url") => {
                r#"<p class="gl-alert gl-alert-warning" role="alert">The hook URL has changed. This log entry cannot be retried.</p>"#
            }
            Some("created") => {
                r#"<p class="gl-alert gl-alert-success" role="status">Webhook created</p>"#
            }
            Some("updated") => {
                r#"<p class="gl-alert gl-alert-success" role="status">Webhook updated</p>"#
            }
            Some("deleted") => {
                r#"<p class="gl-alert gl-alert-success" role="status">Webhook deleted</p>"#
            }
            _ => "",
        }
    }
}

async fn details(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((hook, event)): Path<(i64, i64)>,
    Query(notice): Query<Notice>,
) -> Result<Response, Failure> {
    let (_, digest, mut tx) = admin(&app, &headers, &uri).await?;
    let found = saved(&mut tx, hook, event).await?;
    tx.commit().await.map_err(internal)?;
    let token = csrf_token(&digest, &csrf_message(hook, event));
    let json = |value: &Value| escape(&serde_json::to_string_pretty(value).unwrap_or_default());
    let body = format!(
        r#"<a href="/admin/hooks/{hook}/edit">Recent events</a><h1>Webhook event</h1>{}
        <p>Response status <strong>{}</strong></p><p>{}</p>
        <form action="/admin/hooks/{hook}/hook_logs/{event}/retry" method="post">
        <input type="hidden" name="authenticity_token" value="{token}"><button type="submit">Resend Request</button>
        </form><h2>Request headers</h2><pre>{}</pre><h2>Request body</h2><pre>{}</pre>
        <h2>Response headers</h2><pre>{}</pre><h2>Response body</h2><pre>{}</pre>"#,
        notice.html(),
        escape(&found.response_status),
        escape(&found.url),
        json(&found.request_headers),
        json(&found.request_data),
        json(&found.response_headers),
        escape(&found.response_body)
    );
    Ok(auxiliary_page(&headers, "Webhook event", &body, false, ""))
}

#[derive(Deserialize)]
struct Retry {
    authenticity_token: String,
}

async fn retry(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((hook, event)): Path<(i64, i64)>,
    Form(form): Form<Retry>,
) -> Result<Response, Failure> {
    let (actor, digest, mut tx) = admin(&app, &headers, &uri).await?;
    validate_form(
        &app,
        &headers,
        &digest,
        &csrf_message(hook, event),
        Some(&form.authenticity_token),
    )?;
    let found = saved(&mut tx, hook, event).await?;
    let destination = get_hook(&mut tx, hook, true).await?;
    if found.url != destination.url {
        let detail = format!("/admin/hooks/{hook}/hook_logs/{event}");
        let back_to_detail = headers
            .get(header::REFERER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| url::Url::parse(value).ok())
            .is_some_and(|url| url.origin() == app.origin.origin() && url.path() == detail);
        let path = if back_to_detail {
            detail
        } else {
            format!("/admin/hooks/{hook}/edit")
        };
        return Ok(redirect(format!("{path}?notice=changed_url")));
    }
    rate_limit(&mut tx, &actor, "resend", 5).await?;
    send(
        &app,
        &mut tx,
        &destination,
        found.event_id,
        &found.request_data,
    )
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(redirect(format!("/admin/hooks/{hook}/edit")))
}

fn redirect(path: String) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, path),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
    )
        .into_response()
}
