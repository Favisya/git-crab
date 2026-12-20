use super::input::Input;
use crate::{
    App,
    access::{WebError, WebResult, authenticated_v4, internal, lock_token, missing},
    sessions::{
        authenticate_browser, recovery::send_mail, redirect_to_login, same_origin, valid_email,
    },
    web::{accepts_html, escape, stock_settings},
};
use axum::{
    Form, Json, Router,
    extract::{DefaultBodyLimit, FromRequest, OriginalUri, Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{delete, get, put},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

const PAGE: &str = "/-/profile/emails";
pub(crate) const CONFIRM: &str = "/profile/emails/confirmation";

pub(crate) fn browser_routes() -> Router<App> {
    Router::new()
        .route(PAGE, get(show).post(add_form))
        .route(
            "/-/profile/emails/{id}",
            delete(remove_form).post(remove_form),
        )
        .route(
            "/-/profile/emails/{id}/resend_confirmation_instructions",
            put(resend).post(resend),
        )
        .route(
            CONFIRM,
            get(confirm).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .layer(DefaultBodyLimit::max(16 * 1024))
}

pub(super) fn api_routes() -> Router<App> {
    Router::new()
        .route("/user/emails", get(list_api).post(add_api))
        .route("/user/emails/{id}", get(get_api).delete(remove_api))
        .layer(DefaultBodyLimit::max(16 * 1024))
}

#[derive(Serialize, sqlx::FromRow)]
struct Address {
    id: i64,
    email: String,
    confirmed_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    primary_address: bool,
}

async fn addresses(db: &PgPool, actor: &str, id: Option<i64>) -> WebResult<Vec<Address>> {
    sqlx::query_as(
        "SELECT id,email,confirmed_at,primary_address FROM (
            SELECT primary_email_id AS id,primary_email AS email,primary_email_verified_at AS confirmed_at, true AS primary_address
            FROM accounts WHERE username=$1 AND primary_email IS NOT NULL
            UNION ALL
            SELECT id,email,confirmed_at,false FROM account_secondary_emails WHERE username=$1
            AND (confirmed_at IS NOT NULL OR created_at > clock_timestamp()-interval '3 days')
        ) addresses WHERE $2::bigint IS NULL OR id=$2 ORDER BY primary_address DESC,id",
    )
    .bind(actor).bind(id).fetch_all(db).await.map_err(internal)
}

struct Confirmation {
    raw: String,
    digest: [u8; 32],
}

impl Confirmation {
    fn new() -> Self {
        let raw = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        Self {
            digest: Sha256::digest(raw.as_bytes()).into(),
            raw,
        }
    }

    async fn deliver(self, app: &App, address: &str) {
        let mut link = app
            .origin
            .join(CONFIRM)
            .expect("constant confirmation route");
        link.query_pairs_mut()
            .append_pair("confirmation_token", &self.raw);
        let host = app.origin.host_str().unwrap_or("localhost");
        let body = format!(
            "From: GitCrab <noreply@{host}>\nTo: {address}\nSubject: Confirmation instructions\nContent-Type: text/plain; charset=utf-8\n\nConfirm your email address\n\n{link}\n"
        );
        if let Err(error) = send_mail(&body).await {
            eprintln!("Email confirmation delivery failed: {error}");
            if let Err(error) = sqlx::query(
                "UPDATE account_secondary_emails SET confirmation_sent_at=NULL
                 WHERE confirmation_digest=$1 AND confirmed_at IS NULL",
            )
            .bind(self.digest.as_slice())
            .execute(&app.db)
            .await
            {
                eprintln!("Could not reset the email confirmation delivery state: {error}");
            }
        }
    }
}

async fn lock_account(db: &mut PgConnection, actor: &str, digest: &[u8; 32]) -> WebResult<()> {
    sqlx::query("SELECT FROM accounts WHERE username=$1 FOR NO KEY UPDATE")
        .bind(actor)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    lock_token(db, actor, digest).await
}

pub(crate) async fn charge_confirmation(db: &mut PgConnection, actor: &str) -> WebResult<()> {
    let count = sqlx::query(
        "UPDATE accounts SET
          secondary_email_requests=CASE WHEN secondary_email_window > statement_timestamp()-interval '1 minute'
            THEN secondary_email_requests+1 ELSE 1 END,
          secondary_email_window=CASE WHEN secondary_email_window > statement_timestamp()-interval '1 minute'
            THEN secondary_email_window ELSE statement_timestamp() END
         WHERE username=$1 AND (secondary_email_window IS NULL
          OR secondary_email_window <= statement_timestamp()-interval '1 minute' OR secondary_email_requests < 5)",
    ).bind(actor).execute(db).await.map_err(internal)?;
    if count.rows_affected() == 0 {
        return Err(WebError(
            StatusCode::TOO_MANY_REQUESTS,
            "Please retry shortly",
        ));
    }
    Ok(())
}

async fn add(app: &App, actor: &str, digest: &[u8; 32], email: &str) -> WebResult<Address> {
    let email = email.trim();
    if !valid_email(email) {
        return Err(WebError(StatusCode::BAD_REQUEST, "is invalid"));
    }
    let confirmation = Confirmation::new();
    let mut tx = app.db.begin().await.map_err(internal)?;
    // Primary-address provisioning takes this lock before changing the account row.
    sqlx::query("SELECT pg_advisory_xact_lock(41032,hashtext(lower($1)))")
        .bind(email)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    lock_account(&mut tx, actor, digest).await?;
    charge_confirmation(&mut tx, actor).await?;
    let row = sqlx::query_as(
        "INSERT INTO account_secondary_emails(username,email,confirmation_digest,confirmation_sent_at)
         VALUES($1,$2,$3,clock_timestamp()) RETURNING id,email,confirmed_at,false AS primary_address",
    )
    .bind(actor).bind(email).bind(confirmation.digest.as_slice())
    .fetch_one(&mut *tx).await.map_err(|error| {
        if error.as_database_error().is_some_and(|db| db.is_unique_violation()) {
            WebError(StatusCode::BAD_REQUEST, "has already been taken")
        } else {
            internal(error)
        }
    })?;
    tx.commit().await.map_err(internal)?;
    // Do not hold an account lock during mail delivery.
    let app = app.clone();
    let email = email.to_owned();
    tokio::spawn(async move { confirmation.deliver(&app, &email).await });
    Ok(row)
}

async fn remove(app: &App, actor: &str, digest: &[u8; 32], id: i64) -> WebResult<()> {
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_account(&mut tx, actor, digest).await?;
    let address: String = sqlx::query_scalar(
        "DELETE FROM account_secondary_emails WHERE username=$1 AND id=$2 RETURNING email",
    )
    .bind(actor)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    sqlx::query(
        "UPDATE accounts SET
        public_email=CASE WHEN public_email=$2 THEN '' ELSE public_email END,
        selected_commit_email=NULLIF(selected_commit_email,$2),
        notification_email=NULLIF(notification_email,$2)
        WHERE username=$1 AND $2 IN (public_email,selected_commit_email,notification_email)",
    )
    .bind(actor)
    .bind(&address)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    sqlx::query("UPDATE account_scoped_notification_settings SET notification_email=NULL WHERE username=$1 AND notification_email=$2")
        .bind(actor).bind(address).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)
}

#[derive(Deserialize)]
struct RestAddress {
    email: String,
}

async fn list_api(State(app): State<App>, headers: HeaderMap) -> WebResult<Json<Vec<Address>>> {
    let (actor, _) = authenticated_v4(&app.db, &headers).await?;
    Ok(Json(addresses(&app.db, &actor, None).await?))
}

async fn get_api(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> WebResult<Json<Address>> {
    let (actor, _) = authenticated_v4(&app.db, &headers).await?;
    addresses(&app.db, &actor, Some(id))
        .await?
        .pop()
        .map(Json)
        .ok_or_else(missing)
}

async fn add_api(
    State(app): State<App>,
    headers: HeaderMap,
    Input(input): Input<RestAddress>,
) -> WebResult<Response> {
    let (actor, digest) = authenticated_v4(&app.db, &headers).await?;
    match add(&app, &actor, &digest, &input.email).await {
        Ok(address) => Ok((StatusCode::CREATED, Json(address)).into_response()),
        Err(WebError(StatusCode::BAD_REQUEST, message)) => Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({"message":{"email":[message]}})),
        )
            .into_response()),
        Err(error) => Err(error),
    }
}

async fn remove_api(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> WebResult<StatusCode> {
    let (actor, digest) = authenticated_v4(&app.db, &headers).await?;
    remove(&app, &actor, &digest, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let (actor, _) = match authenticate_browser(&app.db, &headers).await {
        Err(WebError(StatusCode::UNAUTHORIZED, _)) if accepts_html(&headers) => {
            return Ok(redirect_to_login(&app, &uri));
        }
        result => result?,
    };
    page(&app, &headers, &actor, None).await
}

async fn page(
    app: &App,
    headers: &HeaderMap,
    actor: &str,
    notice: Option<&str>,
) -> WebResult<Response> {
    let mut rows = String::new();
    let addresses = addresses(&app.db, actor, None).await?;
    let count = addresses.len();
    let (commit, public, notifications): (Option<String>, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT CASE WHEN use_primary_commit_email THEN coalesce(selected_commit_email,primary_email) END,
                    public_email,coalesce(notification_email,primary_email) FROM accounts WHERE username=$1",
        )
        .bind(actor)
        .fetch_one(&app.db)
        .await
        .map_err(internal)?;
    let warning = if addresses
        .iter()
        .any(|address| address.confirmed_at.is_none())
    {
        r#"<p class="gl-alert gl-alert-warning" role="status">Unverified secondary email addresses expire after three days</p>"#
    } else {
        ""
    };
    for address in addresses {
        let id = address.id;
        let email = escape(&address.email);
        let (variant, verified) = if address.confirmed_at.is_some() {
            ("success", "Verified")
        } else {
            ("danger", "Unverified")
        };
        let badge = format!(
            r#"<span class="gl-mr-2">{email}</span>
<span class="gl-badge badge badge-pill badge-{variant}"><span class="gl-badge-content">{verified}</span></span>"#
        );
        let usages = [
            (commit.as_deref(), "Commit email", "Used for web based operations, such as edits and merges."),
            (public.as_deref(), "Public email", "Your public email will be displayed on your public profile."),
            (notifications.as_deref(), "Default notification email", r#"Used for account notifications if a <a href="/-/profile/notifications" class="!gl-text-link">group-specific email address</a> is not set."#),
        ]
        .into_iter()
        .filter(|(value, _, _)| *value == Some(address.email.as_str()))
        .map(|(_, label, message)| format!(r#"<li class="gl-mt-2">{label}<div class="gl-text-subtle gl-text-sm">{message}</div></li>"#))
        .collect::<String>();
        if address.primary_address {
            rows.push_str(&format!(
                r#"<li class="!gl-px-5">{badge}<ul><li class="gl-mt-2">Primary email
<div class="gl-text-subtle gl-text-sm">Used for avatar detection. You can change it in your <a href="/-/user_settings/profile" class="!gl-text-link">profile settings</a>.</div>
</li>{usages}</ul></li>"#
            ));
            continue;
        }
        let resend = if address.confirmed_at.is_none() {
            format!(
                r#"<a href="{PAGE}/{id}/resend_confirmation_instructions" data-method="put" rel="nofollow" class="gl-button btn btn-sm btn-default gl-mt-2"><span class="gl-button-text">Resend confirmation email</span></a>"#
            )
        } else {
            String::new()
        };
        let sprite = stock_settings::SPRITE;
        rows.push_str(&format!(
            r#"<li class="!gl-px-5" data-testid="email-row-content">
<div class="gl-flex gl-justify-between gl-flex-wrap gl-gap-3">
<div>{badge}<ul>{usages}</ul></div>
<div class="gl-flex gl-items-end gl-grow gl-flex-wrap-reverse gl-gap-3 -gl-m-2 @sm/panel:gl-justify-end">
{resend}
<a href="{PAGE}/{id}" data-method="delete" data-confirm="Are you sure?" data-confirm-btn-variant="danger" data-testid="delete-email-link" class="gl-button btn btn-md btn-default btn-default-tertiary btn-icon has-tooltip" aria-label="Remove" title="Remove" rel="nofollow"><svg class="s16 gl-button-icon"><use href="{sprite}#remove"></use></svg></a>
</div></div></li>"#
        ));
    }
    let notice = notice.map_or_else(String::new, |message| {
        format!(
            r#"<p class="gl-alert gl-alert-info" role="status">{}</p>"#,
            escape(message)
        )
    });
    let content = format!(
        include_str!("../../web/settings/profile_emails.html"),
        warning = warning,
        count = count,
        rows = rows,
        notice = notice
    );
    stock_settings::render(
        app,
        headers,
        actor,
        stock_settings::EMAILS,
        stock_settings::Body::html(&content),
    )
    .await
}

async fn owner(app: &App, headers: &HeaderMap) -> WebResult<(String, [u8; 32])> {
    if !same_origin(app, headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    authenticate_browser(&app.db, headers).await
}

#[derive(Deserialize)]
struct WebAddress {
    #[serde(rename = "email[email]")]
    email: String,
}

async fn add_form(
    State(app): State<App>,
    headers: HeaderMap,
    Form(input): Form<WebAddress>,
) -> WebResult<Response> {
    let (actor, digest) = owner(&app, &headers).await?;
    match add(&app, &actor, &digest, &input.email).await {
        Ok(_) => Ok(Redirect::to(PAGE).into_response()),
        Err(WebError(StatusCode::BAD_REQUEST, message)) => {
            page(&app, &headers, &actor, Some(&format!("Email {message}"))).await
        }
        Err(error) => Err(error),
    }
}

#[derive(Default, Deserialize)]
struct Override {
    #[serde(default, rename = "_method")]
    method: String,
}

async fn remove_form(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<i64>,
    request: Request,
) -> WebResult<Response> {
    let (actor, digest) = owner(&app, &headers).await?;
    method_override(&app, method, request, "delete").await?;
    remove(&app, &actor, &digest, id).await?;
    Ok(Redirect::to(PAGE).into_response())
}

async fn method_override(
    app: &App,
    method: Method,
    request: Request,
    expected: &str,
) -> WebResult<()> {
    if method == Method::POST {
        let Form(form) = Form::<Override>::from_request(request, app)
            .await
            .map_err(|error| WebError(error.status(), "Invalid email form"))?;
        if !form.method.eq_ignore_ascii_case(expected) {
            return Err(WebError(
                StatusCode::METHOD_NOT_ALLOWED,
                "Invalid form method",
            ));
        }
    }
    Ok(())
}

async fn resend(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<i64>,
    request: Request,
) -> WebResult<Response> {
    let (actor, digest) = owner(&app, &headers).await?;
    method_override(&app, method, request, "put").await?;
    let confirmation = Confirmation::new();
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_account(&mut tx, &actor, &digest).await?;
    charge_confirmation(&mut tx, &actor).await?;
    let email: String = sqlx::query_scalar(
        "UPDATE account_secondary_emails SET confirmation_digest=$3,confirmation_sent_at=clock_timestamp()
         WHERE username=$1 AND id=$2 AND confirmed_at IS NULL
         AND (confirmation_sent_at IS NULL OR confirmation_sent_at < clock_timestamp()-interval '1 minute')
         AND created_at > clock_timestamp()-interval '3 days' RETURNING email",
    ).bind(&actor).bind(id).bind(confirmation.digest.as_slice()).fetch_optional(&mut *tx).await
    .map_err(internal)?.ok_or_else(missing)?;
    tx.commit().await.map_err(internal)?;
    tokio::spawn(async move { confirmation.deliver(&app, &email).await });
    Ok(Redirect::to(PAGE).into_response())
}

#[derive(Deserialize)]
struct Confirm {
    confirmation_token: String,
}

async fn confirm(State(app): State<App>, Query(input): Query<Confirm>) -> WebResult<Response> {
    if input.confirmation_token.len() != 64
        || !input
            .confirmation_token
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(missing());
    }
    let digest = Sha256::digest(input.confirmation_token.as_bytes());
    let result = sqlx::query(
        "UPDATE account_secondary_emails SET confirmed_at=clock_timestamp(),confirmation_digest=NULL
         WHERE confirmation_digest=$1 AND confirmed_at IS NULL
         AND created_at > clock_timestamp()-interval '3 days'",
    ).bind(digest.as_slice()).execute(&app.db).await.map_err(internal)?;
    if result.rows_affected() == 0 {
        return Err(missing());
    }
    let mut response = Redirect::to(PAGE).into_response();
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(response)
}
