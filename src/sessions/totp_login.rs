mod stock;

use super::{
    account_lock, cookie, credential_cookie, issue_session, login_csrf, session_secret, totp,
    view::{self, Language},
};
use crate::{
    App,
    access::{WebResult, internal},
};
use axum::{
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

const TTL: u32 = 600;

fn attributes(app: &App) -> (&'static str, &'static str) {
    if app.origin.scheme() == "https" {
        ("__Host-forge_totp", "/")
    } else {
        ("forge_totp", "/users")
    }
}

fn challenge_digest(app: &App, headers: &HeaderMap) -> Option<[u8; 32]> {
    let value = credential_cookie(headers, attributes(app).0)?;
    Some(Sha256::digest(value.as_bytes()).into())
}

fn set_cookie(app: &App, response: &mut Response, secret: &str, ttl: u32) {
    let (name, path) = attributes(app);
    let mut value =
        HeaderValue::from_str(&cookie(app, name, secret, path, ttl)).expect("hex TOTP challenge");
    value.set_sensitive(true);
    response.headers_mut().append(header::SET_COOKIE, value);
}

pub(super) fn clear_cookie(app: &App, headers: &HeaderMap, response: &mut Response) {
    if challenge_digest(app, headers).is_some() {
        set_cookie(app, response, "", 0);
    }
}

pub(super) async fn clear(app: &App, headers: &HeaderMap, db: &mut PgConnection) -> WebResult<()> {
    if let Some(digest) = challenge_digest(app, headers) {
        sqlx::query("DELETE FROM account_totp_challenges WHERE digest=$1")
            .bind(digest.as_slice())
            .execute(db)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

pub(super) async fn show(
    app: &App,
    headers: &HeaderMap,
    lang: Language,
    method: &str,
) -> WebResult<Option<Response>> {
    let Some(digest) = challenge_digest(app, headers) else {
        return Ok(None);
    };
    let remember: Option<bool> = sqlx::query_scalar(
        "SELECT remember FROM account_totp_challenges WHERE digest=$1 AND expires_at>statement_timestamp()",
    )
    .bind(digest.as_slice())
    .fetch_optional(&app.db)
    .await
    .map_err(internal)?;
    Ok(remember.map(|remember| render(app, headers, lang, method == "recovery", remember, None)))
}

pub(super) async fn start(
    app: &App,
    headers: &HeaderMap,
    id: i64,
    password_hash: &str,
    remember: bool,
    mut tx: Transaction<'_, Postgres>,
) -> WebResult<Response> {
    clear(app, headers, &mut tx).await?;
    sqlx::query("DELETE FROM account_totp_challenges WHERE expires_at<=statement_timestamp()")
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let (secret, digest) = session_secret();
    sqlx::query(
        "INSERT INTO account_totp_challenges(digest,account_id,password_fingerprint,remember,expires_at)
         VALUES($1,$2,$3,$4,clock_timestamp()+make_interval(secs=>$5))",
    )
    .bind(digest.as_slice())
    .bind(id)
    .bind(Sha256::digest(password_hash.as_bytes()).as_slice())
    .bind(remember)
    .bind(f64::from(TTL))
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let mut response = render(
        app,
        headers,
        Language::preferred(headers),
        false,
        remember,
        None,
    );
    set_cookie(app, &mut response, &secret, TTL);
    Ok(response)
}

pub(super) async fn verify(
    app: &App,
    headers: &HeaderMap,
    lang: Language,
    form: &login_csrf::Form,
    attempt: &str,
    recovery: bool,
    request_id: Uuid,
) -> WebResult<Response> {
    let expired = || {
        let mut response = view::login_notice(
            lang,
            form,
            lang.text(
                "Your sign-in has expired. Please try again.",
                "Срок действия входа истёк. Попробуйте ещё раз.",
            ),
            StatusCode::UNPROCESSABLE_ENTITY,
        );
        clear_cookie(app, headers, &mut response);
        response
    };
    let Some(digest) = challenge_digest(app, headers) else {
        return Ok(expired());
    };
    let mut tx = app.db.begin().await.map_err(internal)?;
    let account: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT api_id,username,password_hash FROM accounts
         WHERE api_id=(SELECT account_id FROM account_totp_challenges WHERE digest=$1)
         AND password_hash IS NOT NULL FOR NO KEY UPDATE",
    )
    .bind(digest.as_slice())
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some((id, user, hash)) = account else {
        return Ok(expired());
    };
    // Re-read the challenge after acquiring the account lock. Another request may have used it.
    let remember: Option<bool> = sqlx::query_scalar(
        "SELECT remember FROM account_totp_challenges WHERE digest=$1 AND account_id=$2
         AND password_fingerprint=$3 AND expires_at>statement_timestamp()",
    )
    .bind(digest.as_slice())
    .bind(id)
    .bind(Sha256::digest(hash.as_bytes()).as_slice())
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(remember) = remember else {
        clear(app, headers, &mut tx).await?;
        tx.commit().await.map_err(internal)?;
        return Ok(expired());
    };
    if account_lock::locked(&mut tx, &user).await? {
        clear(app, headers, &mut tx).await?;
        tx.commit().await.map_err(internal)?;
        let mut response = account_lock::locked_login_redirect(app);
        clear_cookie(app, headers, &mut response);
        return Ok(response);
    }
    if !totp::consume(app, &mut tx, id, attempt).await? {
        let mail = account_lock::failure(&mut tx, &user).await?;
        tx.commit().await.map_err(internal)?;
        account_lock::notify_bad_otp(app, &user);
        if let Some(mail) = mail {
            mail.deliver(app);
        }
        super::login_audit("two_factor_login", request_id, "invalid_code", Some(id));
        return Ok(render(
            app,
            headers,
            lang,
            recovery,
            remember,
            Some(lang.text(
                "Invalid two-factor code.",
                "Неверный код двухфакторной аутентификации.",
            )),
        ));
    }
    account_lock::clear(&mut tx, &user).await?;
    let mut result = issue_session(app, headers, &user, remember, tx).await?;
    *result.status_mut() = StatusCode::FOUND;
    super::login_audit("two_factor_login", request_id, "success", Some(id));
    Ok(result)
}

fn render(
    app: &App,
    headers: &HeaderMap,
    lang: Language,
    recovery: bool,
    remember: bool,
    error: Option<&str>,
) -> Response {
    let csrf = login_csrf::Form::new(app, headers);
    let (title, description, label, switch) = if recovery {
        (
            lang.text("Enter account recovery code", "Введите код восстановления"),
            lang.text(
                "Enter one of the recovery codes generated when you added two-factor authentication to your account.",
                "Введите один из кодов восстановления, выданных при подключении двухфакторной аутентификации.",
            ),
            lang.text("Recovery code", "Код восстановления"),
            lang.text("Use authenticator app code", "Использовать код приложения"),
        )
    } else {
        (
            lang.text("Enter authenticator app code", "Введите код приложения-аутентификатора"),
            lang.text(
                "Enter the 6-digit one-time passcode generated by your registered authenticator app to verify your identity.",
                "Введите шестизначный одноразовый код из приложения-аутентификатора.",
            ),
            lang.text("6-digit code", "Шестизначный код"),
            lang.text("Recover your account", "Восстановить доступ к аккаунту"),
        )
    };
    let notice = error
        .map(|text| format!("<p role=\"alert\">{}</p>", view::escape(text)))
        .unwrap_or_default();
    let status = if error.is_some() {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::OK
    };
    let token = csrf.token();
    if let Some(html) = stock::page(app, lang, title, &notice, &token, recovery, remember) {
        let mut response = view::response(status, html);
        csrf.set_cookie(&mut response);
        return response;
    }
    let choose = |normal, alternative| if recovery { alternative } else { normal };
    let mut body = include_str!("../../web/login/totp-form.html").to_owned();
    for (field, value) in [
        ("{{title}}", title),
        ("{{description}}", description),
        ("{{label}}", label),
        ("{{method}}", choose("totp", "recovery")),
        ("{{other-method}}", choose("recovery", "totp")),
        ("{{form-id}}", choose("otp-form", "recovery-form")),
        (
            "{{field-id}}",
            choose("user_otp_attempt", "user_recovery_code"),
        ),
        (
            "{{field-testid}}",
            choose("two-fa-code-field", "recovery-code-field"),
        ),
        (
            "{{submit-testid}}",
            choose("verify-code-button", "verify-recovery-code-button"),
        ),
        (
            "{{switch-testid}}",
            choose("recovery-button", "totp-code-button"),
        ),
        ("{{autocomplete}}", choose("one-time-code", "off")),
        ("{{inputmode}}", choose("numeric", "text")),
        ("{{verify}}", lang.text("Verify code", "Проверить код")),
        ("{{switch-method}}", switch),
        ("{{remember}}", if remember { "1" } else { "0" }),
        ("{{csrf}}", &token),
    ] {
        body = body.replace(field, value);
    }
    let mut response = view::response(status, view::frame(lang, &body, title, &notice));
    csrf.set_cookie(&mut response);
    response
}
