use super::{
    authenticate_browser, cookie, cookie_values, has_browser_authorization, passkeys,
    redirect_to_login, same_origin, totp,
};
use crate::{
    App,
    access::{WebError, WebResult, internal},
    v4::groups::{mfa_requirement, start_mfa_grace},
    web::{accepts_html, escape, stock_settings},
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use qrcodegen::{QrCode, QrCodeEcc};
use ring::hmac;
use serde::Deserialize;
use std::{fmt::Write as _, sync::LazyLock};

const MANAGE: &str = "/-/profile/two_factor_auth";
const CODES: &str = "/-/profile/two_factor_auth/codes";
const REMOVE_OTP: &str = "/-/profile/two_factor_auth/destroy_otp";
const TITLE: &str = "Password and authentication";
const NOTICE_COOKIE: &str = "forge_two_factor_notice";
const ASSETS: &str = r#"<script defer src="/assets/profile/two_factor_settings.js"></script>"#;
const RECOVERY_CHUNK: &str = "/assets/webpack/11807.e4886ae6.chunk.js";
const RECOVERY_STYLE: &str = "/assets/page_bundles/profile_two_factor_auth-d7d7262cd0eb3f4f6c4801654bfe4c9ec886a3e92295443b4c65d3022fd42e4a.css";
static CSRF_KEY: LazyLock<hmac::Key> =
    LazyLock::new(|| hmac::Key::new(hmac::HMAC_SHA256, &rand::random::<[u8; 32]>()));

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(MANAGE, get(show).post(register).delete(disable))
        .route(CODES, axum::routing::post(regenerate))
        .route(REMOVE_OTP, axum::routing::post(disable).delete(disable))
        .route("/assets/profile/two_factor_settings.js", get(script))
        .layer(DefaultBodyLimit::max(4096))
}

async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        include_str!("../../web/settings/two_factor_settings.js"),
    )
}

#[derive(Deserialize)]
struct Show {
    two_factor_auth_enabled_successfully: Option<String>,
}

async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(input): Query<Show>,
) -> WebResult<Response> {
    if !has_browser_authorization(&headers)
        && (headers.contains_key(header::AUTHORIZATION) || headers.contains_key("private-token"))
    {
        // Existing programmatic passkey management does not display enrollment material.
        return passkeys::manage(State(app), headers).await;
    }
    let (user, digest) = match authenticate_browser(&app.db, &headers).await {
        Ok(actor) => actor,
        Err(WebError(StatusCode::UNAUTHORIZED, _)) if accepts_html(&headers) => {
            return Ok(redirect_to_login(&app, &uri));
        }
        Err(error) => return Err(error),
    };
    settings(
        &app,
        &headers,
        &user,
        &digest,
        input.two_factor_auth_enabled_successfully.as_deref() == Some("true"),
        None,
    )
    .await
}

fn authenticity_token(digest: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(hmac::sign(&CSRF_KEY, digest))
}

pub(super) fn valid_authenticity_token(digest: &[u8; 32], token: &str) -> bool {
    token.len() == 43
        && URL_SAFE_NO_PAD
            .decode(token)
            .is_ok_and(|bytes| hmac::verify(&CSRF_KEY, digest, &bytes).is_ok())
}

#[derive(Deserialize)]
struct SettingsForm {
    authenticity_token: String,
    current_password: String,
    #[serde(default)]
    pin_code: String,
    #[serde(rename = "_method", default)]
    method: String,
}

async fn authorize(
    app: &App,
    headers: &HeaderMap,
    form: &SettingsForm,
) -> WebResult<(String, [u8; 32])> {
    if !same_origin(app, headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    let actor = authenticate_browser(&app.db, headers).await?;
    if !valid_authenticity_token(&actor.1, &form.authenticity_token) {
        return Err(WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Invalid authenticity token.",
        ));
    }
    Ok(actor)
}

async fn register(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Form(form): Form<SettingsForm>,
) -> WebResult<Response> {
    if form.method == "delete" {
        return disable(State(app), headers, OriginalUri(uri), Form(form)).await;
    }
    let (user, digest) = authorize(&app, &headers, &form).await?;
    match totp::enable(&app, &user, &digest, form.current_password, &form.pin_code).await {
        Ok(codes) => recovery_codes(&app, &headers, &user, codes, true).await,
        Err(WebError(StatusCode::UNPROCESSABLE_ENTITY, message)) => {
            settings(&app, &headers, &user, &digest, false, Some(message)).await
        }
        Err(error) => Err(error),
    }
}

async fn regenerate(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<SettingsForm>,
) -> WebResult<Response> {
    let (user, digest) = authorize(&app, &headers, &form).await?;
    match totp::regenerate(&app, &user, &digest, form.current_password).await {
        Ok(codes) => recovery_codes(&app, &headers, &user, codes, false).await,
        Err(WebError(StatusCode::UNPROCESSABLE_ENTITY, message)) => {
            settings(&app, &headers, &user, &digest, false, Some(message)).await
        }
        Err(error) => Err(error),
    }
}

async fn disable(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Form(form): Form<SettingsForm>,
) -> WebResult<Response> {
    let (user, digest) = authorize(&app, &headers, &form).await?;
    match totp::disable(&app, &user, &digest, form.current_password).await {
        Ok(()) => {
            let mut response = (
                StatusCode::FOUND,
                [
                    (header::LOCATION, MANAGE),
                    (header::CACHE_CONTROL, "no-store"),
                ],
            )
                .into_response();
            let notice = if uri.path() == REMOVE_OTP {
                "removed"
            } else {
                "disabled"
            };
            response
                .headers_mut()
                .append(header::SET_COOKIE, notice_header(&app, notice, 60));
            Ok(response)
        }
        Err(WebError(StatusCode::UNPROCESSABLE_ENTITY, message)) => {
            settings(&app, &headers, &user, &digest, false, Some(message)).await
        }
        Err(error) => Err(error),
    }
}

fn notice_header(app: &App, notice: &str, ttl: u32) -> HeaderValue {
    cookie(app, NOTICE_COOKIE, notice, MANAGE, ttl)
        .parse()
        .expect("fixed two-factor notice cookie")
}

async fn settings(
    app: &App,
    headers: &HeaderMap,
    user: &str,
    digest: &[u8; 32],
    completed: bool,
    error: Option<&str>,
) -> WebResult<Response> {
    start_mfa_grace(&app.db, user).await?;
    let email: Option<String> = sqlx::query_scalar(
        "SELECT CASE WHEN primary_email_verified_at IS NOT NULL THEN primary_email END
         FROM accounts WHERE username=$1",
    )
    .bind(user)
    .fetch_one(&app.db)
    .await
    .map_err(internal)?;
    let token = authenticity_token(digest);
    let mut disable = String::new();
    let mut recovery = "Register a one-time password authenticator first.".to_owned();
    let mut status = "Inactive";
    let authenticator = if let Some(email) = email {
        match totp::begin(app, user, digest).await? {
            Some(secret) => enrollment(app, &email, &secret, &token, error.is_some())?,
            None => {
                status = "Active";
                disable = Action::Disable.form(&token);
                recovery = format!(
                    "<p>If you lose your recovery codes you can generate new ones, invalidating all previous codes.</p>{}",
                    Action::Regenerate.form(&token),
                );
                format!(
                    "<p>You've already registered an OTP authenticator. To register a new OTP authenticator, delete the current one.</p>{}",
                    Action::RemoveOtp.form(&token),
                )
            }
        }
    } else {
        r#"<p><a href="/-/profile/emails">Verify your primary email</a> before enabling two-factor authentication.</p>"#.to_owned()
    };
    let requirement = if status == "Inactive" {
        group_requirement(app, user, &token).await?
    } else {
        String::new()
    };
    let flash = cookie_values(headers, NOTICE_COOKIE).find_map(|value| match value {
        "disabled" => Some("Two-factor authentication has been disabled successfully!"),
        "removed" => Some("One-time password authenticator has been deleted!"),
        _ => None,
    });
    let notice = match error {
        Some(message) => format!(
            r#"<p role="alert" class="gl-text-danger">{}</p>"#,
            escape(message)
        ),
        None if completed && status == "Active" => {
            r#"<p role="status" class="gl-text-success">2FA setup complete!</p>"#.to_owned()
        }
        None if status == "Inactive" => flash.map_or_else(String::new, |message| {
            format!(r#"<p role="status" class="gl-text-success">{message}</p>"#)
        }),
        None => String::new(),
    };
    let passkeys = passkeys::management_content(app, user).await?;
    let stock = stock_settings::enabled(app, stock_settings::TWO_FACTOR_AUTH);
    let body = format!(
        include_str!("../../web/settings/two_factor_settings.html"),
        heading = if stock {
            "Manage authentication"
        } else {
            TITLE
        },
        notice = notice,
        requirement = requirement,
        passkeys = passkeys,
        disable = disable,
        status = status,
        authenticator = authenticator,
        recovery = recovery,
    );
    let mut response = render(app, headers, user, &body).await?;
    if flash.is_some() {
        response
            .headers_mut()
            .append(header::SET_COOKIE, notice_header(app, "", 0));
    }
    Ok(response)
}

async fn group_requirement(app: &App, user: &str, token: &str) -> WebResult<String> {
    let Some(requirement) = mfa_requirement(&app.db, user).await? else {
        return Ok(String::new());
    };
    let skip = requirement
        .grace_until
        .filter(|deadline| *deadline > Utc::now())
        .map_or_else(String::new, |deadline| {
            format!(
                include_str!("../../web/settings/two_factor_skip.html"),
                deadline = deadline.to_rfc3339(),
                date = deadline.format("%Y-%m-%d %H:%M UTC"),
                authenticity_token = token,
            )
        });
    Ok(format!(
        r#"<section class="gl-border gl-rounded-base gl-p-4" role="alert">
  <h2>Secure your account with two-factor authentication (2FA)</h2>
  <p>One or more groups require you to add 2FA to your account. Choose your preferred method below.</p>
  {skip}
</section>"#,
    ))
}

enum Action {
    Disable,
    RemoveOtp,
    Regenerate,
}

impl Action {
    fn form(self, token: &str) -> String {
        let (id, method, path, title, description, variant) = match self {
            Self::Disable => (
                "disable-two-factor",
                "delete",
                MANAGE,
                "Disable 2FA",
                "This will delete all 2FA methods from your account. We recommend keeping 2FA enabled to protect your account.",
                "danger",
            ),
            Self::RemoveOtp => (
                "delete-otp",
                "delete",
                REMOVE_OTP,
                "Delete one-time password authenticator",
                "Are you sure you want to delete this one-time password authenticator?",
                "danger",
            ),
            Self::Regenerate => (
                "regenerate-codes",
                "post",
                CODES,
                "Regenerate recovery codes",
                "Are you sure you want to regenerate recovery codes?",
                "confirm",
            ),
        };
        format!(
            include_str!("../../web/settings/two_factor_action.html"),
            id = id,
            method = method,
            path = path,
            title = title,
            description = description,
            authenticity_token = token,
            variant = variant,
        )
    }
}

fn enrollment(
    app: &App,
    email: &str,
    secret: &str,
    token: &str,
    opened: bool,
) -> WebResult<String> {
    let issuer = app.origin.host_str().unwrap_or("GitCrab");
    let account = format!("{issuer}:{email}");
    let mut uri = url::Url::parse("otpauth://totp/").expect("valid TOTP scheme");
    uri.path_segments_mut()
        .expect("hierarchical TOTP URI")
        .pop_if_empty()
        .push(&account);
    uri.query_pairs_mut()
        .append_pair("secret", secret)
        .append_pair("issuer", issuer);
    let qr = QrCode::encode_text(uri.as_str(), QrCodeEcc::Medium).map_err(internal)?;
    let size = qr.size();
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if qr.get_module(x, y) {
                write!(path, "M{x},{y}h1v1h-1z").expect("writing to String");
            }
        }
    }
    let box_size = size + 8;
    let qr = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" role="img" width="180" height="180" viewBox="-4 -4 {box_size} {box_size}" shape-rendering="crispEdges"><title>Generated QR Code</title><rect x="-4" y="-4" width="{box_size}" height="{box_size}" fill="white"/><path fill="black" d="{path}"/></svg>"#,
    );
    let key = secret
        .as_bytes()
        .chunks(4)
        .map(|part| std::str::from_utf8(part).expect("base32 secret is ASCII"))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(format!(
        include_str!("../../web/settings/two_factor_enroll.html"),
        open = if opened { " open" } else { "" },
        qr = qr,
        account = escape(&account),
        key = escape(&key),
        authenticity_token = token,
    ))
}

async fn recovery_codes(
    app: &App,
    headers: &HeaderMap,
    user: &str,
    codes: Vec<String>,
    completed: bool,
) -> WebResult<Response> {
    let (page, proceed) = if completed {
        (
            stock_settings::TWO_FACTOR_REGISTERED,
            "/-/profile/two_factor_auth?two_factor_auth_enabled_successfully=true",
        )
    } else {
        (stock_settings::TWO_FACTOR_CODES, MANAGE)
    };
    if stock_settings::enabled(app, page)
        && app.stock_ce_assets.as_ref().is_some_and(|assets| {
            assets.contains(RECOVERY_CHUNK) && assets.contains(RECOVERY_STYLE)
        })
    {
        let payload = escape(&serde_json::to_string(&codes).map_err(internal)?);
        let body = format!(
            r#"<div class="js-2fa-recovery-codes" data-codes="{payload}" data-redirect-path="{proceed}"></div>"#,
        );
        let assets = format!(
            r#"<link rel="stylesheet" href="{RECOVERY_STYLE}"><script defer src="{RECOVERY_CHUNK}"></script>"#,
        );
        return stock_settings::render(
            app,
            headers,
            user,
            page,
            stock_settings::Body {
                assets: &assets,
                ..stock_settings::Body::html(&body)
            },
        )
        .await;
    }
    let codes = codes
        .iter()
        .map(|code| {
            format!(
                r#"<li><code data-testid="code-content">{}</code></li>"#,
                escape(code)
            )
        })
        .collect::<String>();
    let body = format!(
        include_str!("../../web/settings/two_factor_recovery.html"),
        codes = codes,
        proceed = proceed,
    );
    render(app, headers, user, &body).await
}

async fn render(app: &App, headers: &HeaderMap, user: &str, body: &str) -> WebResult<Response> {
    if stock_settings::enabled(app, stock_settings::TWO_FACTOR_AUTH) {
        return stock_settings::render(
            app,
            headers,
            user,
            stock_settings::TWO_FACTOR_AUTH,
            stock_settings::Body {
                assets: ASSETS,
                ..stock_settings::Body::html(body)
            },
        )
        .await;
    }
    Ok(passkeys::settings_page(headers, body, TITLE, ASSETS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_token_is_bound_to_the_authorizing_session() {
        let session = [1; 32];
        let token = authenticity_token(&session);
        assert!(valid_authenticity_token(&session, &token));
        assert!(!valid_authenticity_token(&[2; 32], &token));
        assert!(!valid_authenticity_token(&session, &token[1..]));
    }
}
