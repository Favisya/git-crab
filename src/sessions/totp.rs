use super::{lock_browser_account, remember, verify_current_password};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    ci::secrets::Scope,
};
use axum::http::StatusCode;
use data_encoding::{BASE32_NOPAD, HEXLOWER};
use ring::hmac;
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

const SECRET_BYTES: usize = 20;

pub(super) async fn enabled_id(db: &mut PgConnection, id: i64) -> WebResult<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM account_totp WHERE id=$1 AND last_counter IS NOT NULL)",
    )
    .bind(id)
    .fetch_one(db)
    .await
    .map_err(internal)
}

pub(super) async fn begin(app: &App, user: &str, digest: &[u8; 32]) -> WebResult<Option<String>> {
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_browser_account(&mut tx, user, digest).await?;
    let id = account_id(&mut tx, user).await?;
    let secret = match factor(&mut tx, id).await? {
        Some((_, Some(_))) => None,
        Some((ciphertext, None)) => Some(BASE32_NOPAD.encode(&open(app, id, &ciphertext)?)),
        None => {
            let secret = rand::random::<[u8; SECRET_BYTES]>();
            let ciphertext = app
                .ci_key
                .seal_bytes(Uuid::nil(), "", Scope::AccountTotp(id), &secret)
                .map_err(internal)?;
            sqlx::query("INSERT INTO account_totp(id,secret) VALUES($1,$2)")
                .bind(id)
                .bind(ciphertext)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            Some(BASE32_NOPAD.encode(&secret))
        }
    };
    tx.commit().await.map_err(internal)?;
    Ok(secret)
}

pub(super) async fn enable(
    app: &App,
    user: &str,
    digest: &[u8; 32],
    password: String,
    pin: &str,
) -> WebResult<Vec<String>> {
    let (mut tx, id) = settings_transaction(app, user, digest, password).await?;
    let confirmed: bool =
        sqlx::query_scalar("SELECT primary_email IS NOT NULL AND primary_email_verified_at IS NOT NULL FROM accounts WHERE api_id=$1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    if !confirmed {
        return Err(WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Confirm your primary email before configuring two-factor authentication.",
        ));
    }
    let (ciphertext, None) = factor(&mut tx, id).await?.ok_or_else(missing)? else {
        return Err(WebError(
            StatusCode::CONFLICT,
            "Authenticator already registered.",
        ));
    };
    let secret = open(app, id, &ciphertext)?;
    let matched = accepted_counter(&secret, pin, current_counter(), None).ok_or(WebError(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Invalid pin code.",
    ))?;
    let (codes, digests) = recovery_codes(&secret);
    sqlx::query("UPDATE account_totp SET last_counter=$2,recovery_hashes=$3 WHERE id=$1")
        .bind(id)
        .bind(matched)
        .bind(digests)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    revoke_other_sessions(&mut tx, user, digest).await?;
    tx.commit().await.map_err(internal)?;
    Ok(codes)
}

pub(super) async fn regenerate(
    app: &App,
    user: &str,
    digest: &[u8; 32],
    password: String,
) -> WebResult<Vec<String>> {
    let (mut tx, id) = settings_transaction(app, user, digest, password).await?;
    let (ciphertext, Some(_)) = factor(&mut tx, id).await?.ok_or_else(missing)? else {
        return Err(missing());
    };
    let (codes, digests) = recovery_codes(&open(app, id, &ciphertext)?);
    sqlx::query("UPDATE account_totp SET recovery_hashes=$2 WHERE id=$1")
        .bind(id)
        .bind(digests)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(codes)
}

pub(super) async fn disable(
    app: &App,
    user: &str,
    digest: &[u8; 32],
    password: String,
) -> WebResult<()> {
    let (mut tx, id) = settings_transaction(app, user, digest, password).await?;
    sqlx::query("DELETE FROM account_totp WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)
}

async fn settings_transaction(
    app: &App,
    user: &str,
    digest: &[u8; 32],
    password: String,
) -> WebResult<(Transaction<'static, Postgres>, i64)> {
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM accounts WHERE username=$1")
            .bind(user)
            .fetch_one(&app.db)
            .await
            .map_err(internal)?;
    let verified = verify_current_password(hash.clone(), password).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    lock_browser_account(&mut tx, user, digest).await?;
    let id =
        sqlx::query_scalar("SELECT api_id FROM accounts WHERE username=$1 AND password_hash=$2")
            .bind(user)
            .bind(hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or(WebError(
                StatusCode::UNPROCESSABLE_ENTITY,
                "You must provide a valid current password.",
            ))?;
    if !verified {
        let mail = super::account_lock::failure(&mut tx, user).await?;
        tx.commit().await.map_err(internal)?;
        if let Some(mail) = mail {
            mail.deliver(app);
        }
        return Err(WebError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "You must provide a valid current password.",
        ));
    }
    Ok((tx, id))
}

async fn account_id(db: &mut PgConnection, user: &str) -> WebResult<i64> {
    sqlx::query_scalar("SELECT api_id FROM accounts WHERE username=$1")
        .bind(user)
        .fetch_one(db)
        .await
        .map_err(internal)
}

async fn revoke_other_sessions(
    db: &mut PgConnection,
    user: &str,
    digest: &[u8; 32],
) -> WebResult<()> {
    sqlx::query("DELETE FROM browser_sessions WHERE username=$1 AND digest<>$2")
        .bind(user)
        .bind(digest.as_slice())
        .execute(&mut *db)
        .await
        .map_err(internal)?;
    remember::revoke_all(db, user).await.map_err(internal)
}

async fn factor(db: &mut PgConnection, id: i64) -> WebResult<Option<(Vec<u8>, Option<i64>)>> {
    sqlx::query_as("SELECT secret,last_counter FROM account_totp WHERE id=$1")
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(internal)
}

fn open(app: &App, id: i64, ciphertext: &[u8]) -> WebResult<Vec<u8>> {
    app.ci_key
        .open_bytes(Uuid::nil(), "", Scope::AccountTotp(id), ciphertext)
        .map_err(internal)
}

/// The caller holds the account row lock until the challenge and session commit.
pub(super) async fn consume(
    app: &App,
    db: &mut PgConnection,
    id: i64,
    attempt: &str,
) -> WebResult<bool> {
    let Some((ciphertext, Some(last))) = factor(db, id).await? else {
        return Ok(false);
    };
    let secret = open(app, id, &ciphertext)?;
    let attempt = attempt.trim();
    if let Some(counter) = accepted_counter(&secret, attempt, current_counter(), Some(last)) {
        sqlx::query("UPDATE account_totp SET last_counter=$2 WHERE id=$1")
            .bind(id)
            .bind(counter)
            .execute(db)
            .await
            .map_err(internal)?;
        return Ok(true);
    }
    if attempt.len() != 16 || !attempt.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(false);
    }
    let digest = recovery_digest(&secret, &attempt.to_ascii_lowercase());
    let changed = sqlx::query(
        "UPDATE account_totp SET recovery_hashes=array_remove(recovery_hashes,$2::bytea)
         WHERE id=$1 AND $2::bytea=ANY(recovery_hashes)",
    )
    .bind(id)
    .bind(digest)
    .execute(db)
    .await
    .map_err(internal)?;
    Ok(changed.rows_affected() == 1)
}

fn current_counter() -> i64 {
    chrono::Utc::now().timestamp().div_euclid(30)
}

fn accepted_counter(secret: &[u8], attempt: &str, now: i64, last: Option<i64>) -> Option<i64> {
    let mut digits = 0;
    let mut expected = 0;
    for digit in attempt.bytes().filter(|b| !b.is_ascii_whitespace()) {
        if digits == 6 || !digit.is_ascii_digit() {
            return None;
        }
        expected = 10 * expected + u32::from(digit - b'0');
        digits += 1;
    }
    if digits != 6 {
        return None;
    }
    [now - 1, now, now + 1]
        .into_iter()
        .filter(|&counter| counter >= 0 && last.is_none_or(|last| counter > last))
        .find(|&counter| hotp(secret, counter) == expected)
}

fn hotp(secret: &[u8], counter: i64) -> u32 {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let signature = hmac::sign(&key, &counter.to_be_bytes());
    let bytes = signature.as_ref();
    let offset = usize::from(bytes[19] & 15);
    let value = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
    (value & 0x7fff_ffff) % 1_000_000
}

fn recovery_digest(secret: &[u8], code: &str) -> Vec<u8> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let mut hmac = hmac::Context::with_key(&key);
    hmac.update(b"forge.account.totp.recovery.v1\0");
    hmac.update(code.as_bytes());
    hmac.sign().as_ref().to_vec()
}

fn recovery_codes(secret: &[u8]) -> (Vec<String>, Vec<Vec<u8>>) {
    (0..10)
        .map(|_| {
            let code = HEXLOWER.encode(&rand::random::<[u8; 8]>());
            let digest = recovery_digest(secret, &code);
            (code, digest)
        })
        .unzip()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_hotp_vector_and_totp_replay_protection() {
        let secret = b"12345678901234567890";
        assert_eq!(hotp(secret, 0), 755224);
        assert_eq!(hotp(secret, 1), 287082);
        assert_eq!(accepted_counter(secret, "287082", 2, Some(0)), Some(1));
        assert_eq!(accepted_counter(secret, " 287 082 ", 2, Some(0)), Some(1));
        assert_eq!(accepted_counter(secret, "287082", 2, Some(1)), None);
        assert_eq!(accepted_counter(secret, "287082", 3, Some(0)), None);
    }
}
