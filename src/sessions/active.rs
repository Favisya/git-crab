use super::{authenticate_browser, lock_browser_account, redirect_to_login, same_origin};
use crate::{
    App,
    access::{WebError, WebResult, internal},
    web::{accepts_html, auxiliary_page, escape, stock_settings},
};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, OriginalUri, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sqlx::FromRow;
use uuid::Uuid;

const INDEX: &str = "/-/user_settings/active_sessions";
const ASSETS: &str = concat!(
    r#"<link rel="stylesheet" href="/assets/gitlab-ui/style.css">"#,
    r#"<script type="module" src="/assets/gitlab-ui/ssh-keys.js"></script>"#,
);

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(INDEX, get(index))
        .route(
            "/-/user_settings/active_sessions/{id}",
            post(revoke_form).delete(revoke),
        )
        .layer(DefaultBodyLimit::max(4096))
}

#[derive(FromRow)]
struct Session {
    public_id: Uuid,
    created_at: Option<DateTime<Utc>>,
    expires_at: DateTime<Utc>,
    is_current: bool,
    ip_address: Option<String>,
    user_agent: Option<String>,
    last_seen_at: Option<DateTime<Utc>>,
}

async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let (user, current) = match authenticate_browser(&app.db, &headers).await {
        Ok(actor) => actor,
        Err(WebError(StatusCode::UNAUTHORIZED, _)) if accepts_html(&headers) => {
            return Ok(redirect_to_login(&app, &uri));
        }
        Err(error) => return Err(error),
    };
    let sessions: Vec<Session> = sqlx::query_as(
        "SELECT public_id,created_at,expires_at,digest=$2 AS is_current,ip_address,user_agent,last_seen_at
         FROM browser_sessions
         WHERE username=$1 AND expires_at>statement_timestamp()
           AND EXISTS (
               SELECT FROM browser_sessions
               WHERE username=$1 AND digest=$2 AND expires_at>statement_timestamp()
           )
         ORDER BY is_current DESC,last_seen_at DESC NULLS LAST,created_at DESC NULLS LAST,expires_at DESC,public_id",
    )
    .bind(&user)
    .bind(current.as_slice())
    .fetch_all(&app.db)
    .await
    .map_err(internal)?;
    let stock = stock_settings::enabled(&app, stock_settings::ACTIVE_SESSIONS);
    let rows = sessions
        .into_iter()
        .map(|session| row(session, stock))
        .collect::<String>();
    let body = format!(
        include_str!("../../web/settings/active_sessions.html"),
        rows = rows
    );
    if stock {
        return stock_settings::render(
            &app,
            &headers,
            &user,
            stock_settings::ACTIVE_SESSIONS,
            stock_settings::Body::html(&body),
        )
        .await;
    }
    Ok(auxiliary_page(
        &headers,
        "Active sessions",
        &body,
        false,
        ASSETS,
    ))
}

fn row(session: Session, stock: bool) -> String {
    let current = if session.is_current {
        "This is your current session"
    } else {
        "Active session"
    };
    let (label, time) = session
        .created_at
        .map_or(("Expires", session.expires_at), |time| ("Signed in", time));
    let revoke = if session.is_current {
        String::new()
    } else if stock {
        format!(
            r#"<a class="btn btn-danger btn-md gl-button" href="{INDEX}/{}" data-method="delete" rel="nofollow" data-confirm="Are you sure? The device will be signed out of GitCrab and all remember me tokens revoked." data-confirm-btn-variant="danger">Revoke</a>"#,
            session.public_id,
        )
    } else {
        let modal = serde_json::json!({
            "title": "Are you sure?",
            "message": "The device will be signed out of GitCrab and all remember me tokens revoked.",
            "data-testid": "revoke-session-modal",
            "okVariant": "danger",
            "okTitle": "Revoke",
        });
        format!(
            r#"<button type="button" class="btn btn-danger btn-md gl-button js-confirm-modal-button" data-path="{INDEX}/{}" data-method="delete" data-modal-attributes="{}">Revoke</button>"#,
            session.public_id,
            escape(&modal.to_string()),
        )
    };
    let address = session
        .ip_address
        .as_deref()
        .map(escape)
        .map_or_else(String::new, |value| format!("<div>{value}</div>"));
    let device = session
        .user_agent
        .as_deref()
        .map(device_name)
        .map_or_else(String::new, |value| format!("<div>{value}</div>"));
    let last_seen = session
        .last_seen_at
        .filter(|_| !session.is_current)
        .map_or_else(String::new, |value| {
            format!(
                "<div>Last accessed on <time datetime=\"{}\">{}</time></div>",
                value.to_rfc3339(),
                value.format("%d %b %Y %H:%M UTC"),
            )
        });
    format!(
        r#"<li class="list-group-item gl-flex gl-items-center gl-justify-between gl-gap-3 gl-py-3">
          <div><strong>{current}</strong>{address}{device}{last_seen}<div>{label} on <time datetime="{}">{}</time></div></div>{revoke}
        </li>"#,
        time.to_rfc3339(),
        time.format("%d %b %Y %H:%M UTC"),
    )
}

fn device_name(agent: &str) -> String {
    let browser = [
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]
    .into_iter()
    .find(|(marker, _)| agent.contains(marker))
    .map_or("Unknown browser", |(_, name)| name);
    let system = [
        ("Android", "Android"),
        ("iPhone", "iOS"),
        ("iPad", "iOS"),
        ("Windows", "Windows"),
        ("Mac OS", "macOS"),
        ("Linux", "Linux"),
    ]
    .into_iter()
    .find(|(marker, _)| agent.contains(marker))
    .map_or("Unknown OS", |(_, name)| name);
    format!("{browser} on {system}")
}

#[derive(Deserialize)]
struct RevokeForm {
    #[serde(rename = "_method")]
    method: String,
}

async fn revoke_form(
    app: State<App>,
    id: Path<Uuid>,
    headers: HeaderMap,
    Form(input): Form<RevokeForm>,
) -> WebResult<Response> {
    if !input.method.eq_ignore_ascii_case("delete") {
        return Err(WebError(StatusCode::METHOD_NOT_ALLOWED, "Expected DELETE"));
    }
    revoke(app, id, headers).await
}

async fn revoke(
    State(app): State<App>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> WebResult<Response> {
    if !same_origin(&app, &headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    let (user, current) = authenticate_browser(&app.db, &headers).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    // Serialize revocations before locking either session. Two browsers can revoke one another.
    lock_browser_account(&mut tx, &user, &current).await?;
    sqlx::query("DELETE FROM browser_sessions WHERE username=$1 AND public_id=$2 AND expires_at>clock_timestamp()")
        .bind(&user)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    super::remember::revoke_all(&mut tx, &user)
        .await
        .map_err(internal)?;
    // Old releases put the remember duration directly on the browser session.
    sqlx::query(
        "UPDATE browser_sessions SET expires_at=statement_timestamp()+interval '12 hours'
        WHERE username=$1 AND expires_at>statement_timestamp()+interval '12 hours'",
    )
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::FOUND,
        [
            (header::LOCATION, INDEX),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_session_rows_hide_the_current_identifier_and_show_known_times() {
        let public_id = Uuid::from_u128(42);
        let time = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let current = row(
            Session {
                public_id,
                created_at: Some(time),
                expires_at: time,
                is_current: true,
                ip_address: Some("192.0.2.1".into()),
                user_agent: Some("Linux Chrome/123.0.0.0".into()),
                last_seen_at: Some(time),
            },
            false,
        );
        assert!(current.contains("This is your current session"));
        assert!(current.contains("Signed in on"));
        assert!(current.contains("Chrome on Linux"));
        assert!(current.contains("192.0.2.1"));
        assert!(!current.contains("Revoke"));
        assert!(!current.contains(&public_id.to_string()));

        let legacy = row(
            Session {
                public_id,
                created_at: None,
                expires_at: time,
                is_current: false,
                ip_address: None,
                user_agent: None,
                last_seen_at: None,
            },
            false,
        );
        assert!(legacy.contains("Expires on"));
        assert!(legacy.contains(&format!("data-path=\"{INDEX}/{public_id}\"")));
    }
}
