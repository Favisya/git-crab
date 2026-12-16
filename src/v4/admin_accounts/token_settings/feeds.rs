use super::INDEX;
use crate::{
    App,
    access::{WebError, WebResult, internal, random_credential},
    sessions::{authenticate_browser, lock_browser_account, redirect_to_login, same_origin},
    web::accepts_html,
};
use axum::{
    Form, Router,
    extract::{FromRequest, OriginalUri, Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, put},
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

const CALENDAR: &str = "/-/user_settings/personal_access_tokens.ics";
pub(super) const RESET: &str = "/-/profile/reset_feed_token";
const INVALID_FEED: WebError = WebError(StatusCode::UNAUTHORIZED, "Invalid feed token");

pub(in crate::v4::admin_accounts) fn routes() -> Router<App> {
    Router::new()
        .route(CALENDAR, get(calendar))
        .route(RESET, put(reset).post(reset))
}

fn feed_digest(token: &str) -> ([u8; 32], String) {
    let derived = Sha256::digest(format!("{CALENDAR}\0{token}").as_bytes());
    let credential = format!("glft-{derived:x}");
    (Sha256::digest(credential.as_bytes()).into(), credential)
}

pub(super) async fn token(db: &PgPool, owner: &str) -> WebResult<String> {
    let existing: Option<String> =
        sqlx::query_scalar("SELECT token FROM account_personal_token_feeds WHERE username=$1")
            .bind(owner)
            .fetch_optional(db)
            .await
            .map_err(internal)?;
    if let Some(existing) = existing {
        return Ok(existing);
    }
    let (token, _) = random_credential("glft-");
    let (digest, _) = feed_digest(&token);
    sqlx::query_scalar("INSERT INTO account_personal_token_feeds(username,token,calendar_digest) VALUES($1,$2,$3)
        ON CONFLICT(username) DO UPDATE SET token=account_personal_token_feeds.token RETURNING token")
        .bind(owner).bind(token).bind(digest.as_slice()).fetch_one(db).await.map_err(internal)
}

async fn replace(db: &mut PgConnection, owner: &str) -> WebResult<()> {
    let (token, _) = random_credential("glft-");
    let (digest, _) = feed_digest(&token);
    sqlx::query("INSERT INTO account_personal_token_feeds(username,token,calendar_digest) VALUES($1,$2,$3)
        ON CONFLICT(username) DO UPDATE SET token=EXCLUDED.token,calendar_digest=EXCLUDED.calendar_digest")
        .bind(owner).bind(token).bind(digest.as_slice()).execute(db).await.map_err(internal)?;
    Ok(())
}

#[derive(Deserialize)]
struct CalendarQuery {
    feed_token: Option<String>,
}

async fn calendar(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<CalendarQuery>,
) -> WebResult<Response> {
    let Some(credential) = query.feed_token else {
        let (owner, _) = match authenticate_browser(&app.db, &headers).await {
            Err(WebError(StatusCode::UNAUTHORIZED, _)) if accepts_html(&headers) => {
                return Ok(redirect_to_login(&app, &uri));
            }
            result => result?,
        };
        let (_, credential) = feed_digest(&token(&app.db, &owner).await?);
        return Ok((
            StatusCode::FOUND,
            [
                (header::CACHE_CONTROL, "no-store"),
                (header::REFERRER_POLICY, "no-referrer"),
            ],
            Redirect::temporary(&format!("{CALENDAR}?feed_token={credential}")),
        )
            .into_response());
    };
    if credential.len() != 69 || !credential.starts_with("glft-") {
        return Err(INVALID_FEED);
    }
    let digest = Sha256::digest(credential.as_bytes());
    let owner: String = sqlx::query_scalar(
        "SELECT username FROM account_personal_token_feeds WHERE calendar_digest=$1",
    )
    .bind(digest.as_slice())
    .fetch_optional(&app.db)
    .await
    .map_err(internal)?
    .ok_or(INVALID_FEED)?;
    let rows: Vec<(i64, String, NaiveDate, DateTime<Utc>)> = sqlx::query_as(
        "SELECT id,name,expires_at,created_at FROM personal_access_tokens WHERE username=$1
           AND revoked_at IS NULL AND expires_at>(statement_timestamp() AT TIME ZONE 'UTC')::date
         ORDER BY expires_at,id",
    )
    .bind(owner)
    .fetch_all(&app.db)
    .await
    .map_err(internal)?;
    let mut body = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//GitCrab//Personal access token expirations//EN\r\n",
    );
    for (id, name, date, created_at) in rows {
        let date = date.format("%Y%m%d");
        let timestamp = created_at.format("%Y%m%dT%H%M%SZ");
        let name = name
            .replace('\\', "\\\\")
            .replace(';', "\\;")
            .replace(',', "\\,")
            .replace(['\r', '\n'], " ");
        body.push_str(&format!("BEGIN:VEVENT\r\nUID:pat-{id}@{host}\r\nDTSTAMP:{timestamp}\r\nDTSTART;VALUE=DATE:{date}\r\nDTEND;VALUE=DATE:{date}\r\nSUMMARY:Token '{name}' expires today\r\nEND:VEVENT\r\n",host=app.origin.host_str().unwrap_or("localhost")));
    }
    body.push_str("END:VCALENDAR\r\n");
    Ok((
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        body,
    )
        .into_response())
}

#[derive(Deserialize)]
struct ResetForm {
    #[serde(rename = "_method")]
    method: String,
}

async fn reset(
    State(app): State<App>,
    headers: HeaderMap,
    method: Method,
    request: Request,
) -> WebResult<Response> {
    if !same_origin(&app, &headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    let (owner, digest) = authenticate_browser(&app.db, &headers).await?;
    if method == Method::POST {
        let Form(form) = Form::<ResetForm>::from_request(request, &app)
            .await
            .map_err(|error| WebError(error.status(), "Invalid feed token form"))?;
        if !form.method.eq_ignore_ascii_case("put") {
            return Err(WebError(StatusCode::METHOD_NOT_ALLOWED, "Expected PUT"));
        }
    }
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_browser_account(&mut tx, &owner, &digest).await?;
    replace(&mut tx, &owner).await?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::FOUND,
        [(header::CACHE_CONTROL, "no-store")],
        Redirect::to(INDEX),
    )
        .into_response())
}
