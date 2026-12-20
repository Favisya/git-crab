use super::{ACCOUNTS, SLUG, Target, groups, permission};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    sessions,
    v4::lifecycle,
    web::{escape, stock_settings},
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(ACCOUNTS, get(index).post(confirm))
        .route("/-/user_settings/integration_accounts/new", get(new))
        .route(
            "/-/user_settings/integration_accounts/deny",
            post(deny).delete(deny),
        )
        .route(
            "/-/user_settings/integration_accounts/{id}",
            post(revoke).delete(revoke),
        )
        .layer(DefaultBodyLimit::max(4096))
}

fn forbidden() -> WebError {
    WebError(StatusCode::FORBIDDEN, "Forbidden")
}

async fn page(
    app: &App,
    headers: &HeaderMap,
    user: &str,
    page: stock_settings::Page,
    html: &str,
) -> WebResult<Response> {
    let mut response =
        stock_settings::render(app, headers, user, page, stock_settings::Body::html(html)).await?;
    // Send no challenge path or query in Referer. A no-referrer document
    // produces Origin: null on form submissions and fails the same-origin check.
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("strict-origin"),
    );
    Ok(response)
}

fn redirect() -> Response {
    (
        StatusCode::SEE_OTHER,
        [
            (header::LOCATION, ACCOUNTS),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response()
}

// Bind each action to the browser session and a particular challenge or grant.
fn sign(session: &[u8; 32], action: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, session);
    URL_SAFE_NO_PAD.encode(hmac::sign(
        &key,
        format!("mattermost:v2:{action}").as_bytes(),
    ))
}

fn valid(session: &[u8; 32], action: &str, token: &str) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, session);
    token.len() == 43
        && URL_SAFE_NO_PAD.decode(token).is_ok_and(|bytes| {
            hmac::verify(&key, format!("mattermost:v2:{action}").as_bytes(), &bytes).is_ok()
        })
}

async fn authorized(
    app: &App,
    headers: &HeaderMap,
    action: &str,
    csrf: &str,
) -> WebResult<(String, [u8; 32])> {
    if !sessions::same_origin(app, headers) {
        return Err(forbidden());
    }
    let actor = sessions::authenticate_browser(&app.db, headers).await?;
    if !valid(&actor.1, action, csrf) {
        return Err(forbidden());
    }
    Ok(actor)
}

#[derive(Deserialize)]
struct Challenge {
    token: String,
}
#[derive(Deserialize)]
struct Decision {
    token: String,
    #[serde(default)]
    authenticity_token: String,
}
#[derive(Deserialize)]
struct Revoke {
    #[serde(default)]
    authenticity_token: String,
}

#[derive(FromRow)]
struct Pending {
    id: i64,
    project_id: Uuid,
    integration_id: i64,
    team_domain: String,
    chat_name: String,
}

// Read before locking: the second check after acquiring the service lock
// discards stale links, including concurrent configuration changes.
async fn pending(db: &mut PgConnection, secret: &str, user: &str) -> WebResult<(Pending, String)> {
    if secret.len() != 64 || !secret.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let digest = Sha256::digest(secret.as_bytes());
    let row:Pending=sqlx::query_as("SELECT id,project_id,integration_id,team_domain,chat_name
        FROM mattermost_command_accounts WHERE challenge_digest=$1 AND expires_at>statement_timestamp()")
        .bind(&digest[..]).fetch_optional(&mut *db).await.map_err(internal)?.ok_or_else(missing)?;
    if !lifecycle::is_writable(db, row.project_id).await? {
        return Err(missing());
    }
    let target = Target {
        project: Some(row.project_id),
        group: None,
    };
    target.lock(db, SLUG).await?;
    if !target
        .lookup(db, SLUG)
        .await?
        .is_some_and(|s| s.active && s.id == row.integration_id)
    {
        return Err(missing());
    }
    sqlx::query(
        "SELECT id FROM mattermost_command_accounts WHERE id=$1 AND challenge_digest=$2
        AND expires_at>statement_timestamp() FOR UPDATE",
    )
    .bind(row.id)
    .bind(&digest[..])
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let (project, _) = permission(db, row.project_id, user)
        .await?
        .ok_or_else(missing)?;
    Ok((row, format!("{}/{}", project.owner, project.name)))
}

async fn new(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(form): Query<Challenge>,
) -> WebResult<Response> {
    let (user, digest) = match sessions::authenticate_browser(&app.db, &headers).await {
        Ok(actor) => actor,
        Err(WebError(StatusCode::UNAUTHORIZED, _)) => {
            return Ok(sessions::redirect_to_login(&app, &uri));
        }
        Err(err) => return Err(err),
    };
    let mut db = app.db.begin().await.map_err(internal)?;
    groups::lock_shared(&mut db).await?;
    let (request, path) = pending(&mut db, &form.token, &user).await?;
    db.commit().await.map_err(internal)?;
    let html = format!(
        include_str!("../../../../web/settings/integration_accounts/new.html"),
        name = escape(&request.chat_name),
        team = escape(&request.team_domain),
        actor = escape(&user),
        path = escape(&path),
        accounts = ACCOUNTS,
        token = form.token,
        csrf = sign(&digest, &form.token),
    );
    page(
        &app,
        &headers,
        &user,
        stock_settings::INTEGRATION_ACCOUNT_NEW,
        &html,
    )
    .await
}

async fn confirm(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Decision>,
) -> WebResult<Response> {
    decide(&app, &headers, form, true).await
}

async fn deny(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<Decision>,
) -> WebResult<Response> {
    decide(&app, &headers, form, false).await
}

async fn decide(
    app: &App,
    headers: &HeaderMap,
    form: Decision,
    approve: bool,
) -> WebResult<Response> {
    let (user, digest) = authorized(app, headers, &form.token, &form.authenticity_token).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    groups::lock_shared(&mut tx).await?;
    sessions::lock_browser_account(&mut tx, &user, &digest).await?;
    let (request, _) = pending(&mut tx, &form.token, &user).await?;
    let changed=if approve{
        sqlx::query("UPDATE mattermost_command_accounts SET username=$2,challenge_digest=NULL,expires_at=NULL,can_execute=true
            WHERE id=$1 AND expires_at>clock_timestamp()")
            .bind(request.id).bind(&user).execute(&mut *tx).await
    }else{
        sqlx::query("DELETE FROM mattermost_command_accounts WHERE id=$1 AND username IS NULL")
            .bind(request.id).execute(&mut *tx).await
    }.map_err(internal)?;
    if changed.rows_affected() != 1 {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(redirect())
}

async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let (user, digest) = match sessions::authenticate_browser(&app.db, &headers).await {
        Ok(actor) => actor,
        Err(WebError(StatusCode::UNAUTHORIZED, _)) => {
            return Ok(sessions::redirect_to_login(&app, &uri));
        }
        Err(err) => return Err(err),
    };
    let rows:Vec<(i64,String,String,Option<String>)>=sqlx::query_as("SELECT c.id,c.chat_name,c.team_domain,p.owner||'/'||p.name
        FROM mattermost_command_accounts c LEFT JOIN project_membership p ON p.actor=c.username AND p.id=c.project_id
        WHERE c.username=$1 ORDER BY c.id")
        .bind(&user).fetch_all(&app.db).await.map_err(internal)?;
    let count = rows.len();
    let accounts = if rows.is_empty() {
        r#"<div class="gl-text-subtle">You do not have any connected integration accounts.</div>"#
            .to_string()
    } else {
        let rows = rows
            .into_iter()
            .map(|(id, name, team, path)| {
                format!(
                    include_str!("../../../../web/settings/integration_accounts/chat_name.html"),
                    id = id,
                    name = escape(&name),
                    team = escape(&team),
                    path = escape(path.as_deref().unwrap_or("Unavailable project")),
                    accounts = ACCOUNTS,
                    csrf = sign(&digest, &format!("revoke:{id}")),
                )
            })
            .collect::<String>();
        format!(
            include_str!("../../../../web/settings/integration_accounts/table.html"),
            rows = rows
        )
    };
    let html = format!(
        include_str!("../../../../web/settings/integration_accounts/index.html"),
        count = count,
        accounts = accounts,
        sprite = stock_settings::SPRITE,
    );
    page(
        &app,
        &headers,
        &user,
        stock_settings::INTEGRATION_ACCOUNTS,
        &html,
    )
    .await
}

async fn revoke(
    State(app): State<App>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Form(form): Form<Revoke>,
) -> WebResult<Response> {
    let (user, digest) = authorized(
        &app,
        &headers,
        &format!("revoke:{id}"),
        &form.authenticity_token,
    )
    .await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    sessions::lock_browser_account(&mut tx, &user, &digest).await?;
    let affected =
        sqlx::query("DELETE FROM mattermost_command_accounts WHERE id=$1 AND username=$2")
            .bind(id)
            .bind(&user)
            .execute(&mut *tx)
            .await
            .map_err(internal)?
            .rows_affected();
    if affected != 1 {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(redirect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn csrf_is_session_and_action_bound() {
        let token = sign(&[9; 32], "approve");
        assert!(valid(&[9; 32], "approve", &token));
        assert!(!valid(&[7; 32], "approve", &token));
        assert!(!valid(&[9; 32], "revoke", &token));
        assert!(!valid(&[9; 32], "approve", ""));
    }
}
