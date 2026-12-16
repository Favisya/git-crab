use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    sessions::{self, recovery::send_mail, registration, valid_email},
    v4::profile_emails::charge_confirmation,
};
use axum::{
    extract::{Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

pub(crate) const CONFIRM: &str = "/users/confirmation";

#[derive(sqlx::FromRow)]
struct Address {
    primary_email: Option<String>,
    primary_email_id: i64,
    primary_email_verified_at: Option<DateTime<Utc>>,
    password_hash: Option<String>,
}

async fn address(db: impl sqlx::PgExecutor<'_>, actor: &str) -> WebResult<Address> {
    sqlx::query_as(
        "SELECT primary_email,primary_email_id,primary_email_verified_at,password_hash FROM accounts WHERE username=$1",
    )
    .bind(actor).fetch_optional(db).await.map_err(internal)?.ok_or_else(missing)
}

fn invalid(message: &'static str) -> WebError {
    WebError(StatusCode::UNPROCESSABLE_ENTITY, message)
}

pub(super) struct Change {
    old: Address,
    email: String,
}

impl Change {
    pub(super) async fn prepare(
        db: &PgPool,
        actor: &str,
        email: String,
        password: String,
    ) -> WebResult<Option<Self>> {
        let old = address(db, actor).await?;
        let email = email.trim().to_ascii_lowercase();
        if old
            .primary_email
            .as_deref()
            .map_or(email.is_empty(), |value| value.eq_ignore_ascii_case(&email))
        {
            return Ok(None);
        }
        if !valid_email(&email) {
            return Err(invalid("Email is invalid"));
        }
        if !sessions::verify_current_password(old.password_hash.clone(), password).await? {
            return Err(invalid("Invalid password"));
        }
        Ok(Some(Self { old, email }))
    }

    pub(super) async fn lock(&self, db: &mut PgConnection, actor: &str) -> WebResult<()> {
        lock_addresses(db, actor, self.old.primary_email.as_deref(), &self.email).await
    }

    pub(super) async fn apply(self, db: &mut PgConnection, actor: &str) -> WebResult<Option<Mail>> {
        let current = address(&mut *db, actor).await?;
        if current.primary_email != self.old.primary_email
            || current.password_hash != self.old.password_hash
        {
            return Err(invalid(
                "Account settings changed. Enter your password again.",
            ));
        }
        ensure_available(&mut *db, actor, &self.email).await?;
        let verified: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM account_secondary_emails WHERE username=$1 AND lower(email)=$2 AND confirmed_at IS NOT NULL)")
            .bind(actor)
            .bind(&self.email)
            .fetch_one(&mut *db)
            .await
            .map_err(internal)?;
        if verified {
            promote(db, actor, current, &self.email).await?;
            return Ok(None);
        }
        charge_confirmation(db, actor).await?;
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let digest = Sha256::digest(token.as_bytes());
        sqlx::query(
            "UPDATE accounts SET pending_primary_email=$2,primary_email_confirmation=$3,
             primary_email_confirmation_expires_at=statement_timestamp()+interval '3 days' WHERE username=$1",
        ).bind(actor).bind(&self.email).bind(digest.as_slice()).execute(db).await.map_err(internal)?;
        Ok(Some(Mail {
            email: self.email,
            token,
        }))
    }
}

async fn lock_addresses(
    db: &mut PgConnection,
    actor: &str,
    old: Option<&str>,
    new: &str,
) -> WebResult<()> {
    registration::lock_username(db, actor).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(41032,address_hash) FROM (
        SELECT DISTINCT hashtext(lower(email)) AS address_hash FROM unnest(ARRAY[$1::text,$2]) AS a(email)
        WHERE email IS NOT NULL ORDER BY address_hash
    ) addresses")
    .bind(old).bind(new).execute(db).await.map_err(internal)?;
    Ok(())
}

async fn ensure_available(db: &mut PgConnection, actor: &str, email: &str) -> WebResult<()> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM accounts WHERE lower(primary_email)=$2 AND username<>$1)
         OR EXISTS(SELECT FROM account_secondary_emails WHERE lower(email)=$2 AND username<>$1
           AND (confirmed_at IS NOT NULL OR created_at > statement_timestamp()-interval '3 days'))
         OR EXISTS(SELECT FROM account_registrations WHERE lower(email)=$2)",
    )
    .bind(actor)
    .bind(email)
    .fetch_one(db)
    .await
    .map_err(internal)?;
    if taken {
        return Err(invalid("Email has already been taken"));
    }
    Ok(())
}

async fn promote(db: &mut PgConnection, actor: &str, old: Address, email: &str) -> WebResult<()> {
    let linked: Option<(i64, Option<DateTime<Utc>>, String)> = sqlx::query_as(
        "DELETE FROM account_secondary_emails WHERE username=$1 AND lower(email)=$2 RETURNING id,confirmed_at,email",
    ).bind(actor).bind(email).fetch_optional(&mut *db).await.map_err(internal)?;
    let (id, verified_at, email) = match linked {
        Some((id, date, address)) => (Some(id), date, address),
        None => (None, None, email.to_owned()),
    };
    sqlx::query("UPDATE accounts SET primary_email=$2,primary_email_id=coalesce($3,nextval('account_email_ids')),
           pending_primary_email=NULL,primary_email_confirmation=NULL,primary_email_confirmation_expires_at=NULL
           WHERE username=$1")
        .bind(actor).bind(email).bind(id).execute(&mut *db).await.map_err(internal)?;
    if let Some(verified_at) = verified_at {
        sqlx::query("UPDATE accounts SET primary_email_verified_at=$2 WHERE username=$1")
            .bind(actor)
            .bind(verified_at)
            .execute(&mut *db)
            .await
            .map_err(internal)?;
    }
    if let Some(email) = old.primary_email {
        sqlx::query(
            "INSERT INTO account_secondary_emails(id,username,email,confirmed_at)
                        VALUES($1,$2,$3,coalesce($4,statement_timestamp()))",
        )
        .bind(old.primary_email_id)
        .bind(actor)
        .bind(email)
        .bind(old.primary_email_verified_at)
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    }
    Ok(())
}

pub(super) struct Mail {
    email: String,
    token: String,
}

impl Mail {
    pub(super) fn send(self, app: App) {
        tokio::spawn(async move {
            let mut link = app
                .origin
                .join(CONFIRM)
                .expect("constant confirmation route");
            link.query_pairs_mut()
                .append_pair("confirmation_token", &self.token);
            let host = app.origin.host_str().unwrap_or("localhost");
            let body = format!(
                "From: GitCrab <noreply@{host}>\nTo: {}\nSubject: Confirmation instructions\nContent-Type: text/plain; charset=utf-8\n\nConfirm your new primary email address\n\n{link}\n",
                self.email,
            );
            if let Err(error) = send_mail(&body).await {
                eprintln!("Primary email confirmation delivery failed: {error}");
            }
        });
    }
}

#[derive(Deserialize)]
pub(super) struct Input {
    confirmation_token: String,
}

pub(super) async fn confirm(
    State(app): State<App>,
    Query(input): Query<Input>,
) -> WebResult<Response> {
    let token = input.confirmation_token;
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let digest = Sha256::digest(token.as_bytes());
    let (actor, email, old): (String, String, Option<String>) = sqlx::query_as(
        "SELECT username,pending_primary_email,primary_email FROM accounts
         WHERE primary_email_confirmation=$1 AND primary_email_confirmation_expires_at>statement_timestamp()",
    ).bind(digest.as_slice()).fetch_optional(&app.db).await.map_err(internal)?.ok_or_else(missing)?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_addresses(&mut tx, &actor, old.as_deref(), &email).await?;
    sqlx::query("SELECT FROM accounts WHERE username=$1 AND primary_email_confirmation=$2
          AND primary_email IS NOT DISTINCT FROM $3 AND primary_email_confirmation_expires_at>statement_timestamp()
          FOR NO KEY UPDATE")
        .bind(&actor).bind(digest.as_slice()).bind(old).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?;
    ensure_available(&mut tx, &actor, &email).await?;
    let old = address(&mut *tx, &actor).await?;
    promote(&mut tx, &actor, old, &email).await?;
    tx.commit().await.map_err(internal)?;
    let mut response = Redirect::to(super::PATH).into_response();
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    Ok(response)
}
