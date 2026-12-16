//! Passwordless WebAuthn, with single-use, browser-bound ceremony state.
use super::{
    PASSWORD_WORK, issue_session, same_origin,
    view::{self, Language},
};
use crate::{
    App,
    access::{WebError, WebResult, authenticated_token, internal, lock_token, missing},
};
use argon2::{
    Argon2,
    password_hash::{PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Form,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Postgres;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;
use webauthn_rs::prelude::*;

const MANAGE: &str = "/-/profile/two_factor_auth";
enum Ceremony {
    Register {
        state: PasskeyRegistration,
        actor: String,
        session: [u8; 32],
    },
    Login(DiscoverableAuthentication),
}
#[derive(Default)]
pub struct Challenges(Mutex<HashMap<[u8; 32], (Instant, Ceremony)>>);
impl Challenges {
    fn insert(&self, ceremony: Ceremony) -> WebResult<String> {
        let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let mut map = self.0.lock().map_err(internal)?;
        let now = Instant::now();
        map.retain(|_, (expiry, _)| *expiry > now);
        if map.len() >= 4096 {
            return Err(WebError(StatusCode::TOO_MANY_REQUESTS, "Try again shortly"));
        }
        map.insert(
            Sha256::digest(secret.as_bytes()).into(),
            (now + Duration::from_secs(300), ceremony),
        );
        Ok(secret)
    }
    fn take(&self, headers: &HeaderMap) -> WebResult<Ceremony> {
        let secret = headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|all| {
                all.split(';')
                    .find_map(|f| f.trim().strip_prefix("forge_webauthn="))
            })
            .ok_or_else(invalid)?;
        let key: [u8; 32] = Sha256::digest(secret.as_bytes()).into();
        self.0
            .lock()
            .map_err(internal)?
            .remove(&key)
            .filter(|(expires, _)| *expires > Instant::now())
            .map(|(_, ceremony)| ceremony)
            .ok_or_else(invalid)
    }
}
fn invalid() -> WebError {
    WebError(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Passkey verification could not be completed. Start again.",
    )
}
fn origin_check(app: &App, h: &HeaderMap) -> WebResult<()> {
    if same_origin(app, h) {
        Ok(())
    } else {
        Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ))
    }
}
fn relying_party(app: &App) -> Option<Webauthn> {
    let host = app.origin.domain()?;
    if app.origin.scheme() != "https" && host != "localhost" {
        return None;
    }
    WebauthnBuilder::new(host, &app.origin)
        .ok()?
        .rp_name("GitCrab")
        .build()
        .ok()
}
fn html(headers: &HeaderMap, body: &str, title: &str) -> Response {
    let lang = Language::preferred(headers);
    let form = view::frame(lang, body, title, "").replace(
        "</head>",
        "<script defer src=\"/assets/login/passkeys.js\"></script></head>",
    );
    view::response(StatusCode::OK, form)
}
pub(super) fn settings_page(
    headers: &HeaderMap,
    body: &str,
    title: &str,
    assets: &str,
) -> Response {
    let content = format!(r#"<section class="passkey-settings">{body}</section>"#);
    crate::web::auxiliary_page(
        headers,
        title,
        &content,
        false,
        &format!(
            r#"<link rel="stylesheet" href="/assets/login/settings.css"><script defer src="/assets/login/passkeys.js"></script>{assets}"#
        ),
    )
}
fn challenge_cookie(app: &App, mut response: Response, secret: &str) -> Response {
    let secure = if app.origin.scheme() == "https" {
        "; Secure"
    } else {
        ""
    };
    response.headers_mut().append(
        header::SET_COOKIE,
        format!("forge_webauthn={secret}; Path=/; HttpOnly; SameSite=Strict; Max-Age=300{secure}")
            .parse()
            .expect("hex challenge cookie"),
    );
    response
}
fn unavailable(h: &HeaderMap) -> Response {
    html(
        h,
        "<h2>Sign in with passkey</h2><p role=\"alert\">Use the configured HTTPS domain or localhost to use passkeys.</p><a href=\"/users/sign_in\">Back to sign-in</a>",
        "Sign in with passkey",
    )
}
pub async fn login_redirect() -> Redirect {
    Redirect::to("/users/sign_in")
}
#[derive(Default, Deserialize)]
pub struct Assertion {
    #[serde(default)]
    device_response: String,
    #[serde(default)]
    remember_me: String,
}
pub async fn authenticate(
    State(app): State<App>,
    h: HeaderMap,
    Form(form): Form<Assertion>,
) -> WebResult<Response> {
    origin_check(&app, &h)?;
    let Some(rp) = relying_party(&app) else {
        return Ok(unavailable(&h));
    };
    let remember = form.remember_me == "1";
    if form.device_response.is_empty() {
        let (options, state) = rp.start_discoverable_authentication().map_err(internal)?;
        let spec = view::escape(&serde_json::to_string(&options.public_key).map_err(internal)?);
        let flag = if remember { "1" } else { "0" };
        let body = format!(
            r#"<h2>Sign in with passkey</h2><p>Follow the instructions on your browser or password manager to continue. Insert your physical key, if you have any.</p>
            <form action="/users/passkeys/sign_in" method="post" data-ceremony="authenticate" data-public-key="{spec}"><input type="hidden" name="device_response" data-response>
            <input type="hidden" name="remember_me" value="{flag}"><p role="status" data-testid="passkey-authentication-status"></p>
            <button type="submit" class="primary" data-testid="passkey-authentication-try-again" data-start>Try again</button></form><a class="secondary" data-testid="passkey-authentication-back" href="/users/sign_in">Back to sign-in</a>"#
        );
        let secret = app.passkeys.insert(Ceremony::Login(state))?;
        return Ok(challenge_cookie(
            &app,
            html(&h, &body, "Sign in with passkey"),
            &secret,
        ));
    }
    let Ceremony::Login(state) = app.passkeys.take(&h)? else {
        return Err(invalid());
    };
    let credential: PublicKeyCredential =
        serde_json::from_str(&form.device_response).map_err(|_| invalid())?;
    let (handle, id) = rp
        .identify_discoverable_authentication(&credential)
        .map_err(|_| invalid())?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    let user: String = sqlx::query_scalar(
        "SELECT username FROM accounts WHERE webauthn_handle=$1 FOR NO KEY UPDATE",
    )
    .bind(handle)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(invalid)?;
    let (stored,count):(sqlx::types::Json<Passkey>,i64)=sqlx::query_as("SELECT passkey,sign_count FROM account_passkeys WHERE username=$1 AND credential_id=$2 FOR UPDATE").bind(&user).bind(id).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(invalid)?;
    let mut stored = stored.0;
    let result = rp
        .finish_discoverable_authentication_v2(&credential, state, &stored)
        .map_err(|_| invalid())?;
    let new_count = i64::from(result.counter());
    if !result.user_verified() || ((new_count != 0 || count != 0) && new_count <= count) {
        return Err(invalid());
    }
    if super::account_lock::locked(&mut tx, &user).await? {
        return Ok(super::account_lock::locked_login_redirect(&app));
    }
    stored.update_credential(&result);
    sqlx::query("UPDATE account_passkeys SET passkey=$3,sign_count=$4,last_used_at=clock_timestamp() WHERE username=$1 AND credential_id=$2").bind(&user).bind(id).bind(sqlx::types::Json(stored)).bind(new_count).execute(&mut *tx).await.map_err(internal)?;
    super::account_lock::clear(&mut tx, &user).await?;
    issue_session(&app, &h, &user, remember, tx).await
}

pub async fn manage(State(app): State<App>, h: HeaderMap) -> WebResult<Response> {
    let (user, _) = authenticated_token(&app.db, &h).await?;
    let passkeys = management_content(&app, &user).await?;
    Ok(settings_page(
        &h,
        &format!("<h1>Password and authentication</h1>{passkeys}"),
        "Password and authentication",
        "",
    ))
}

pub(super) async fn management_content(app: &App, user: &str) -> WebResult<String> {
    let rows:Vec<(i64,String,String,Option<String>)>=sqlx::query_as("SELECT id,name,created_at::date::text,last_used_at::date::text FROM account_passkeys WHERE username=$1 ORDER BY id").bind(user).fetch_all(&app.db).await.map_err(internal)?;
    let mut body = String::from(
        "<h2>Manage passkeys</h2><a href=\"/-/profile/passkeys/new\">Add passkey</a><table><thead><tr><th>Name</th><th>Added on</th><th>Last used</th><th>Actions</th></tr></thead><tbody>",
    );
    if rows.is_empty() {
        body.push_str("<tr><td colspan=\"4\">No passkeys added.</td></tr>")
    }
    for (id, name, created, last) in rows {
        body.push_str(&format!(r#"<tr><td>{}</td><td>{created}</td><td>{}</td><td><details><summary>Delete</summary><form action="/-/profile/passkeys/{id}" method="post"><label>Current password<input type="password" name="current_password" autocomplete="current-password" required></label><button>Delete passkey</button></form></details></td></tr>"#,view::escape(&name),last.unwrap_or_default()));
    }
    body.push_str("</tbody></table>");
    Ok(body)
}

pub async fn enroll(State(app): State<App>, h: HeaderMap) -> WebResult<Response> {
    let (actor, session) = authenticated_token(&app.db, &h).await?;
    let Some(rp) = relying_party(&app) else {
        return Ok(unavailable(&h));
    };
    let (handle, name): (Uuid, String) = sqlx::query_as(
        "SELECT webauthn_handle,coalesce(display_name,username) FROM accounts WHERE username=$1",
    )
    .bind(&actor)
    .fetch_one(&app.db)
    .await
    .map_err(internal)?;
    let ids: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT credential_id FROM account_passkeys WHERE username=$1")
            .bind(&actor)
            .fetch_all(&app.db)
            .await
            .map_err(internal)?;
    let (options, state) = rp
        .start_passkey_registration(handle, &actor, &name, Some(ids))
        .map_err(internal)?;
    let mut options = serde_json::to_value(options.public_key).map_err(internal)?;
    options["authenticatorSelection"]["residentKey"] = json!("required");
    options["authenticatorSelection"]["requireResidentKey"] = json!(true);
    let spec = view::escape(&options.to_string());
    let body = format!(
        r#"<h2>Add passkey</h2><form action="/-/profile/passkeys" method="post" data-ceremony="register" data-public-key="{spec}">
        <input type="hidden" name="device_registration[device_response]" data-response>
        <div class="group"><label for="device_name">Name</label><input id="device_name" data-testid="device-name-input" name="device_registration[name]" required maxlength="255"></div>
        <div class="group"><label for="current_password">Current password</label><input id="current_password" data-testid="current-password-input" name="current_password" type="password" autocomplete="current-password" required></div>
        <p role="status"></p><button class="primary" type="submit" data-start>Add passkey</button> <a data-testid="cancel-btn" href="/-/profile/two_factor_auth">Cancel</a></form>"#
    );
    let secret = app.passkeys.insert(Ceremony::Register {
        state,
        actor,
        session,
    })?;
    Ok(challenge_cookie(
        &app,
        settings_page(&h, &body, "Add passkey", ""),
        &secret,
    ))
}

#[derive(Deserialize)]
pub struct Enrollment {
    #[serde(rename = "device_registration[device_response]")]
    response: String,
    #[serde(rename = "device_registration[name]")]
    name: String,
    current_password: String,
}
async fn verified_password(app: &App, user: &str, password: String) -> WebResult<String> {
    if password.len() > 1024 {
        return Err(invalid());
    }
    let full_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM accounts WHERE username=$1")
            .bind(user)
            .fetch_one(&app.db)
            .await
            .map_err(internal)?;
    let hash = full_hash.ok_or_else(invalid)?;
    let permit = PASSWORD_WORK
        .try_acquire()
        .map_err(|_| WebError(StatusCode::TOO_MANY_REQUESTS, "Please retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        PasswordHash::new(&hash)
            .ok()
            .and_then(|h| {
                Argon2::default()
                    .verify_password(password.as_bytes(), &h)
                    .ok()
            })
            .map(|()| hash)
            .ok_or(WebError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "You must provide a valid current password.",
            ))
    })
    .await
    .map_err(internal)?
}
async fn lock_credential_owner(
    app: &App,
    user: &str,
    password: String,
    digest: &[u8; 32],
) -> WebResult<sqlx::Transaction<'static, Postgres>> {
    let hash = verified_password(app, user, password).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    let active =
        sqlx::query("SELECT FROM accounts WHERE username=$1 AND password_hash=$2 FOR UPDATE")
            .bind(user)
            .bind(hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
    if active.is_none() {
        return Err(invalid());
    }
    // Recheck the authorizing credential before writing the passkey or sessions.
    lock_token(&mut tx, user, digest).await?;
    Ok(tx)
}
pub async fn create(
    State(app): State<App>,
    h: HeaderMap,
    Form(form): Form<Enrollment>,
) -> WebResult<Response> {
    origin_check(&app, &h)?;
    let (user, digest) = authenticated_token(&app.db, &h).await?;
    let Ceremony::Register {
        state,
        actor,
        session,
    } = app.passkeys.take(&h)?
    else {
        return Err(invalid());
    };
    if actor != user || digest != session {
        return Err(invalid());
    }
    let name = form.name.trim();
    if name.is_empty() || name.chars().count() > 255 || name.chars().any(char::is_control) {
        return Err(invalid());
    }
    let rp = relying_party(&app).ok_or_else(invalid)?;
    let credential: RegisterPublicKeyCredential =
        serde_json::from_str(&form.response).map_err(|_| invalid())?;
    let key = rp
        .finish_passkey_registration(&credential, &state)
        .map_err(|_| invalid())?;
    let mut tx = lock_credential_owner(&app, &user, form.current_password, &digest).await?;
    let rows=sqlx::query("INSERT INTO account_passkeys(username,credential_id,passkey,name) VALUES ($1,$2,$3,$4) ON CONFLICT(credential_id) DO NOTHING")
        .bind(user).bind(key.cred_id().as_slice()).bind(sqlx::types::Json(&key)).bind(name).execute(&mut *tx).await.map_err(internal)?.rows_affected();
    if rows != 1 {
        return Err(invalid());
    }
    tx.commit().await.map_err(internal)?;
    Ok(Redirect::to(MANAGE).into_response())
}
#[derive(Deserialize)]
pub struct Remove {
    current_password: String,
}
pub async fn delete(
    State(app): State<App>,
    Path(id): Path<i64>,
    h: HeaderMap,
    Form(form): Form<Remove>,
) -> WebResult<Response> {
    origin_check(&app, &h)?;
    let (user, digest) = authenticated_token(&app.db, &h).await?;
    let mut tx = lock_credential_owner(&app, &user, form.current_password, &digest).await?;
    let rows = sqlx::query("DELETE FROM account_passkeys WHERE username=$1 AND id=$2")
        .bind(&user)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?
        .rows_affected();
    if rows != 1 {
        return Err(missing());
    }
    sqlx::query("DELETE FROM browser_sessions WHERE username=$1 AND digest<>$2")
        .bind(&user)
        .bind(digest.as_slice())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    super::remember::revoke_all(&mut tx, &user)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Redirect::to(MANAGE).into_response())
}
