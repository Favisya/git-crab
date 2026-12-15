use super::{authenticate_browser, lock_browser_account, same_origin, two_factor_settings};
use crate::{
    App,
    access::{WebError, WebResult, internal},
    v4::groups::mfa_requirement,
};
use axum::{
    Form, Router,
    extract::State,
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use chrono::Utc;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const SETTINGS: &str = "/-/profile/two_factor_auth";
const SKIP: &str = "/-/profile/two_factor_auth/skip";

pub(crate) fn routes() -> Router<App> {
    Router::new().route(SKIP, post(skip).patch(skip))
}

pub(super) async fn gate(
    app: &App,
    path: &str,
    html: bool,
    secret: &str,
) -> WebResult<Option<Response>> {
    if exempt(path) {
        return Ok(None);
    }
    let owner: Option<String> = sqlx::query_scalar(
        "SELECT s.username FROM browser_sessions s JOIN accounts a USING(username)
         WHERE s.digest=$1 AND s.expires_at>clock_timestamp()
           AND (s.group_mfa_grace_skipped_until IS NULL OR s.group_mfa_grace_skipped_until<=clock_timestamp())
           AND EXISTS(SELECT FROM namespaces WHERE require_two_factor_authentication)
           AND NOT EXISTS(SELECT FROM account_totp t WHERE t.id=a.api_id AND t.last_counter IS NOT NULL)",
    )
    .bind(Sha256::digest(secret.as_bytes()).as_slice())
    .fetch_optional(&app.db)
    .await
    .map_err(internal)?;
    let Some(owner) = owner else {
        return Ok(None);
    };
    if mfa_requirement(&app.db, &owner).await?.is_none() {
        return Ok(None);
    }
    if html && !path.starts_with("/api/") {
        Ok(Some(redirect(SETTINGS)))
    } else {
        // HTTP Basic would open a browser dialog for background requests on the enrollment page.
        Ok(Some(
            (
                StatusCode::UNAUTHORIZED,
                [(header::CACHE_CONTROL, "no-store")],
                "Two-factor authentication is required.",
            )
                .into_response(),
        ))
    }
}

fn exempt(path: &str) -> bool {
    path.starts_with("/assets/")
        || path.starts_with("/health/")
        || path.starts_with("/-/health")
        || path == SETTINGS
        || path.starts_with("/-/profile/two_factor_auth/")
        || path == "/-/profile/emails"
        || path.starts_with("/-/profile/emails/")
        || matches!(
            path,
            "/users/sign_in"
                | "/users/sign_out"
                | "/users/sign_up"
                | "/users"
                | "/users/password"
                | "/users/password/new"
                | "/users/password/edit"
                | "/users/unlock"
                | "/users/unlock/new"
                | "/users/passkeys/sign_in"
        )
}

#[derive(Deserialize)]
struct Skip {
    authenticity_token: String,
    #[serde(rename = "_method", default)]
    method: String,
}

async fn skip(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    Form(form): Form<Skip>,
) -> WebResult<Response> {
    if method == Method::POST && form.method != "patch" {
        return Err(WebError(
            StatusCode::METHOD_NOT_ALLOWED,
            "Use PATCH to skip enrollment.",
        ));
    }
    if !same_origin(&app, &headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required.",
        ));
    }
    let (owner, digest) = authenticate_browser(&app.db, &headers).await?;
    if !two_factor_settings::valid_authenticity_token(&digest, &form.authenticity_token) {
        return Err(WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid authenticity token.",
        ));
    }
    let Some(until) = mfa_requirement(&app.db, &owner)
        .await?
        .and_then(|policy| policy.grace_until)
        .filter(|until| *until > Utc::now())
    else {
        return Ok(redirect(SETTINGS));
    };
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_browser_account(&mut tx, &owner, &digest).await?;
    sqlx::query("UPDATE browser_sessions SET group_mfa_grace_skipped_until=$2 WHERE digest=$1")
        .bind(digest.as_slice())
        .bind(until)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(redirect("/"))
}

fn redirect(path: &str) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, path),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response()
}
