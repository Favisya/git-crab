use super::{FIELDS, Key, KeyId, NewKey, Usage, date_at_midnight};
use crate::{
    App,
    access::{WebError, WebResult, authenticated_token, identify, internal, missing},
    sessions::{redirect_to_login, same_origin},
    web::{accepts_html, auxiliary_page, escape, stock_settings},
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, OriginalUri, Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, Days, Utc};
use russh::keys::PublicKey;
use serde::Deserialize;

const INDEX: &str = "/-/user_settings/ssh_keys";
const ASSETS: &str = r#"<link rel="stylesheet" href="/assets/gitlab-ui/style.css"><script type="module" src="/assets/gitlab-ui/ssh-keys.js"></script>"#;
const STOCK_DEPS: &str = concat!(
    r#"<script defer src="/assets/webpack/40766.1f98c195.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/55652.47759675.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/63819.357202a3.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/3584.0f30c301.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/84564.aad6b3fd.chunk.js"></script>"#,
);
const STOCK_EMPTY: &str = "/assets/illustrations/empty-state/empty-access-md-4ffd05f4c8b1559b122e14dd44f36d4a12670f4791051228d7687c2badb134d4.svg";

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(INDEX, get(index).post(create))
        .route(
            "/-/user_settings/ssh_keys/{id}",
            get(show).post(remove_form).delete(remove),
        )
        .layer(DefaultBodyLimit::max(32 * 1024))
}

fn read_error(app: &App, headers: &HeaderMap, uri: &Uri, error: WebError) -> Response {
    if error.0 == StatusCode::UNAUTHORIZED && accepts_html(headers) {
        redirect_to_login(app, uri)
    } else {
        error.into_response()
    }
}

async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let user = match identify(&app.db, &headers).await {
        Ok(user) => user,
        Err(error) => return Ok(read_error(&app, &headers, &uri, error)),
    };
    index_page(&app, &headers, &user, &KeyForm::default(), None).await
}

async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
) -> WebResult<Response> {
    let user = match identify(&app.db, &headers).await {
        Ok(user) => user,
        Err(error) => return Ok(read_error(&app, &headers, &uri, error)),
    };
    let id = id.parse::<i64>().map_err(|_| missing())?;
    let key: Key = sqlx::query_as(&format!(
        "SELECT {FIELDS} FROM ssh_keys WHERE api_id=$1 AND username=$2 AND NOT deploy"
    ))
    .bind(id)
    .bind(&user)
    .fetch_optional(&app.db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    details_page(&app, &headers, &user, &key).await
}

#[derive(Default, Deserialize)]
struct KeyForm {
    #[serde(rename = "key[key]")]
    public_key: String,
    #[serde(rename = "key[title]")]
    title: String,
    #[serde(default, rename = "key[usage_type]")]
    usage_type: Usage,
    #[serde(default, rename = "key[expires_at]")]
    expires_at: String,
}

impl KeyForm {
    fn new_key(&self) -> WebResult<NewKey> {
        let expires = self.expires_at.trim();
        let expires_at = if expires.is_empty() {
            None
        } else {
            Some(date_at_midnight(expires).map_err(|_| {
                WebError(StatusCode::BAD_REQUEST, "Enter a date in YYYY-MM-DD format")
            })?)
        };
        Ok(NewKey {
            title: self.title.clone(),
            public_key: self.public_key.clone(),
            usage_type: self.usage_type,
            expires_at,
        })
    }
}

async fn write_actor(app: &App, headers: &HeaderMap) -> WebResult<(String, [u8; 32])> {
    if !same_origin(app, headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    authenticated_token(&app.db, headers).await
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Form(input): Form<KeyForm>,
) -> WebResult<Response> {
    let (user, digest) = write_actor(&app, &headers).await?;
    let result = match input.new_key() {
        Ok(new_key) => super::register(&app.db, &user, &digest, new_key).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(key) => Ok(found(&format!("{INDEX}/{}", key.api_id))),
        Err(WebError(StatusCode::BAD_REQUEST | StatusCode::CONFLICT, message)) => {
            index_page(&app, &headers, &user, &input, Some(message)).await
        }
        Err(error) => Err(error),
    }
}

#[derive(Deserialize)]
struct RemoveForm {
    #[serde(rename = "_method")]
    method: String,
}

async fn remove_form(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Form(input): Form<RemoveForm>,
) -> WebResult<Response> {
    if !input.method.eq_ignore_ascii_case("delete") {
        return Err(WebError(StatusCode::METHOD_NOT_ALLOWED, "Expected DELETE"));
    }
    remove(State(app), Path(id), headers).await
}

async fn remove(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let (user, digest) = write_actor(&app, &headers).await?;
    let id = id.parse::<i64>().map_err(|_| missing())?;
    super::delete(&app.db, &user, &digest, KeyId::Number(id)).await?;
    Ok(found(INDEX))
}

fn found(location: &str) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, location),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response()
}

async fn index_page(
    app: &App,
    headers: &HeaderMap,
    user: &str,
    input: &KeyForm,
    error: Option<&str>,
) -> WebResult<Response> {
    let keys: Vec<Key> = sqlx::query_as(&format!(
        "SELECT {FIELDS} FROM ssh_keys WHERE username=$1 AND NOT deploy ORDER BY api_id DESC"
    ))
    .bind(user)
    .fetch_all(&app.db)
    .await
    .map_err(internal)?;
    let stock = stock_settings::enabled(app, stock_settings::SSH_KEYS);
    let body = if keys.is_empty() {
        let illustration = if stock {
            STOCK_EMPTY
        } else {
            "/assets/gitlab-ui/empty-access-md.svg"
        };
        format!(
            include_str!("../../web/settings/ssh_keys/empty.html"),
            illustration = illustration
        )
    } else {
        format!(
            include_str!("../../web/settings/ssh_keys/table.html"),
            rows = keys.iter().map(key_row).collect::<String>(),
        )
    };
    let hidden = if stock {
        r#"style="display:none""#
    } else {
        "hidden"
    };
    let form = key_form(input, error);
    let page = format!(
        include_str!("../../web/settings/ssh_keys/index.html"),
        count = keys.len(),
        toggle_hidden = if error.is_some() { hidden } else { "" },
        form_hidden = if error.is_none() { hidden } else { "" },
        form = form,
        body = body,
    );
    if stock {
        return stock_settings::render(
            app,
            headers,
            user,
            stock_settings::SSH_KEYS,
            stock_settings::Body {
                assets: STOCK_DEPS,
                ..stock_settings::Body::html(&page)
            },
        )
        .await;
    }
    Ok(auxiliary_page(
        headers,
        "SSH keys · User Settings",
        &page,
        false,
        ASSETS,
    ))
}

fn key_form(input: &KeyForm, error: Option<&str>) -> String {
    let error = error.map_or_else(String::new, |message| {
        format!(
            r#"<div class="gl-alert gl-alert-danger gl-mb-4" role="alert">{}</div>"#,
            escape(message)
        )
    });
    // An invalid submission could have contained private material. Never put it back in the HTML.
    let public = PublicKey::from_openssh(input.public_key.trim())
        .ok()
        .and_then(|key| super::material(&key).ok())
        .map_or_else(String::new, |key| escape(&key));
    let select = |kind: Usage| {
        if input.usage_type == kind {
            "selected"
        } else {
            ""
        }
    };
    format!(
        include_str!("../../web/settings/ssh_keys/form.html"),
        error = error,
        public = public,
        title = escape(&input.title),
        auth = select(Usage::Auth),
        signing = select(Usage::Signing),
        both = select(Usage::AuthAndSigning),
        min_date = Utc::now().date_naive() + Days::new(1),
        expires = escape(&input.expires_at),
    )
}

fn usage(kind: Usage) -> &'static str {
    match kind {
        Usage::Auth => "Authentication",
        Usage::Signing => "Signing",
        Usage::AuthAndSigning => "Authentication &amp; Signing",
    }
}

fn date(value: Option<DateTime<Utc>>, format: &str) -> String {
    value.map_or_else(|| "Never".into(), |date| date.format(format).to_string())
}

fn time_ago(value: Option<DateTime<Utc>>) -> String {
    value.map_or_else(
        || "Never".into(),
        |date| {
            let display = date.format("%b %-d, %Y %-I:%M%P");
            format!(
                r#"<time datetime="{}" title="{display}">{display}</time>"#,
                date.to_rfc3339(),
            )
        },
    )
}

fn expiry(value: Option<DateTime<Utc>>, format: &str) -> String {
    let text = date(value, format);
    if value.is_some_and(|date| date <= Utc::now()) {
        format!(r#"<span class="gl-text-danger">Expired {text}</span>"#)
    } else {
        text
    }
}

fn md5_fingerprint(key: &Key) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let material = key.public_key.as_ref()?.split_ascii_whitespace().nth(1)?;
    let bytes = STANDARD.decode(material).ok()?;
    // Legacy fingerprint is for display only; SSH authorization continues to use SHA-256.
    Some(
        md5::compute(bytes)
            .0
            .map(|byte| format!("{byte:02x}"))
            .join(":"),
    )
}

fn delete_attributes(key: &Key) -> String {
    let modal = serde_json::json!({
        "data-testid": "ssh-key-delete-modal",
        "title": "Are you sure you want to delete this SSH key?",
        "message": format!("This action cannot be undone, and will permanently delete the {} SSH key", key.title),
        "okVariant": "danger",
        "okTitle": "Delete"
    });
    format!(
        r#"data-testid="delete-ssh-key-button" data-path="{INDEX}/{}" data-method="delete" data-modal-attributes="{}""#,
        key.api_id,
        escape(&modal.to_string()),
    )
}

fn key_row(key: &Key) -> String {
    format!(
        include_str!("../../web/settings/ssh_keys/row.html"),
        id = key.api_id,
        title = escape(&key.title),
        fingerprint = escape(md5_fingerprint(key).as_deref().unwrap_or(&key.fingerprint)),
        usage = usage(key.usage_type),
        created = time_ago(key.created_at),
        last_used = time_ago(key.last_used_at),
        expires = expiry(key.expires_at, "%Y-%m-%d"),
        delete = delete_attributes(key),
    )
}

async fn details_page(
    app: &App,
    headers: &HeaderMap,
    user: &str,
    key: &Key,
) -> WebResult<Response> {
    let title = escape(&key.title);
    let stock = stock_settings::enabled(app, stock_settings::SSH_KEY);
    let medium = "%b %-d, %Y %-I:%M%P";
    let page = format!(
        include_str!("../../web/settings/ssh_keys/details.html"),
        title = title,
        delete = delete_attributes(key),
        usage = usage(key.usage_type),
        created = date(key.created_at, medium),
        last_used = date(key.last_used_at, medium),
        expires = expiry(key.expires_at, medium),
        public_key = escape(key.public_key.as_deref().unwrap_or_default()),
        clipboard_target = if stock {
            r##"data-clipboard-target="#ssh-public-key""##
        } else {
            ""
        },
        md5 = escape(md5_fingerprint(key).as_deref().unwrap_or("Unavailable")),
        sha256 = escape(
            key.fingerprint
                .strip_prefix("SHA256:")
                .unwrap_or(&key.fingerprint)
        ),
    );
    if stock {
        let key_path = format!("{INDEX}/{}", key.api_id);
        return stock_settings::render(
            app,
            headers,
            user,
            stock_settings::SSH_KEY,
            stock_settings::Body {
                assets: STOCK_DEPS,
                breadcrumb: Some((&key.title, &key_path)),
                ..stock_settings::Body::html(&page)
            },
        )
        .await;
    }
    Ok(auxiliary_page(
        headers,
        &format!("{title} · SSH keys"),
        &page,
        false,
        ASSETS,
    ))
}
