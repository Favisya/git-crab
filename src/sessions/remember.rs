use super::{SESSION_TTL, cookie, credential_cookie, insert_session, session_secret};
use crate::{
    App,
    access::{WebResult, internal},
};
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

const TTL: i32 = 14 * 86400;
const COOKIE: &str = "forge_remember";

pub(super) fn secret(headers: &HeaderMap) -> Option<&str> {
    credential_cookie(headers, COOKIE)
}

pub(super) fn header(app: &App, secret: &str) -> String {
    cookie(
        app,
        COOKIE,
        secret,
        "/",
        if secret.is_empty() { 0 } else { TTL as u32 },
    )
}

pub(super) async fn issue(db: &mut PgConnection, username: &str) -> WebResult<String> {
    let (secret, digest) = session_secret();
    sqlx::query(
        "INSERT INTO browser_remember_tokens(digest,username,expires_at)
        VALUES($1,$2,statement_timestamp()+make_interval(secs => $3))",
    )
    .bind(digest.as_slice())
    .bind(username)
    .bind(f64::from(TTL))
    .execute(db)
    .await
    .map_err(internal)?;
    Ok(secret)
}

pub(super) async fn resume(
    app: &App,
    headers: &HeaderMap,
    secret: &str,
) -> WebResult<Option<String>> {
    let digest = Sha256::digest(secret.as_bytes());
    let owner: Option<String> = sqlx::query_scalar(
        "SELECT username FROM browser_remember_tokens WHERE digest=$1 AND expires_at>statement_timestamp()",
    ).bind(digest.as_slice()).fetch_optional(&app.db).await.map_err(internal)?;
    let Some(owner) = owner else {
        return Ok(None);
    };
    let mut tx = app.db.begin().await.map_err(internal)?;
    // Invalidation and regular sign-in serialize at the same account row.
    let locked: Option<bool> = sqlx::query_scalar(
        "SELECT blocked OR coalesce(login_locked_until>statement_timestamp(),false) FROM accounts WHERE username=$1 FOR SHARE",
    )
        .bind(&owner)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
    if locked == Some(true) {
        remove(&mut tx, secret).await?;
        tx.commit().await.map_err(internal)?;
        return Ok(None);
    }
    if sqlx::query("SELECT FROM browser_remember_tokens WHERE digest=$1 AND username=$2 AND expires_at>statement_timestamp() FOR SHARE")
        .bind(digest.as_slice()).bind(&owner).fetch_optional(&mut *tx).await.map_err(internal)?.is_none()
    {
        return Ok(None);
    }
    let (session, session_digest) = session_secret();
    insert_session(&mut tx, headers, &owner, &session_digest, SESSION_TTL).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Some(session))
}

pub(super) async fn remove(db: &mut PgConnection, secret: &str) -> WebResult<()> {
    sqlx::query("DELETE FROM browser_remember_tokens WHERE digest=$1")
        .bind(Sha256::digest(secret.as_bytes()).as_slice())
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

pub(super) async fn revoke_all(db: &mut PgConnection, owner: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM browser_remember_tokens WHERE username=$1")
        .bind(owner)
        .execute(db)
        .await?;
    Ok(())
}
