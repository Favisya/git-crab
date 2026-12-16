//! Manual approval by default. A public trial can opt in to username-only accounts.
use super::{
    PASSWORD_WORK, same_origin,
    view::{self, Language},
};
use crate::{
    App,
    access::{WebError, WebResult, internal, valid_name},
};
use anyhow::{Context, Result, ensure};
use argon2::{Argon2, password_hash::PasswordHasher};
use axum::{
    Form,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
};
use serde::Deserialize;
use sqlx::PgPool;

#[derive(Deserialize, Default)]
pub struct Signup {
    #[serde(default, rename = "new_user[first_name]")]
    first_name: String,
    #[serde(default, rename = "new_user[last_name]")]
    last_name: String,
    #[serde(rename = "new_user[username]")]
    username: String,
    #[serde(default, rename = "new_user[email]")]
    email: String,
    #[serde(rename = "new_user[password]")]
    password: String,
}
fn trial() -> bool {
    std::env::var("GITCRAB_TRIAL_SIGNUP").as_deref() == Ok("true")
}

pub fn enabled() -> bool {
    !std::env::var("FORGE_SIGNUP_ENABLED").is_ok_and(|v| matches!(v.as_str(), "false" | "0"))
}
pub(crate) async fn signup_enabled(db: &PgPool) -> WebResult<bool> {
    if !enabled() {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT signup_enabled FROM instance_settings")
        .fetch_one(db)
        .await
        .map_err(internal)
}
pub(crate) async fn minimum_password_length(db: &PgPool) -> WebResult<usize> {
    sqlx::query_scalar::<_, i32>("SELECT minimum_password_length FROM instance_settings")
        .fetch_one(db)
        .await
        .map(|n| n as usize)
        .map_err(internal)
}
fn page(lang: Language, input: &Signup, error: Option<&str>) -> Response {
    let title = lang.text("Sign up", "Регистрация");
    let identity = if trial() {
        lang.text(
            r#"<p data-testid="trial-signup">Public test instance. Use a disposable username and a unique password. No email recovery. Do not upload sensitive data.</p>"#,
            r#"<p data-testid="trial-signup">Публичный тестовый сервер. Используйте временный логин и уникальный пароль. Восстановление по почте недоступно. Не загружайте конфиденциальные данные.</p>"#,
        )
    } else {
        include_str!("../../web/login/signup-identity.html")
    };
    let form = include_str!("../../web/login/signup-form.html").replace("{{identity}}", identity);
    // Substitute each original marker once without treating data entered in one field as template text.
    let mut body = String::new();
    let mut rest = form.as_str();
    while let Some((prefix, suffix)) = rest.split_once("{{") {
        body.push_str(prefix);
        let (name, tail) = suffix.split_once("}}").expect("registration form marker");
        let value = match name {
            "first-name" => lang.text("First name", "Имя"),
            "last-name" => lang.text("Last name", "Фамилия"),
            "username" => lang.text("Username", "Имя пользователя"),
            "password" => lang.text("Password", "Пароль"),
            "email-hint" => lang.text(
                "We recommend a work email address.",
                "Рекомендуем использовать рабочую почту.",
            ),
            "password-hint" => lang.text(
                "Minimum length is 8 characters.",
                "Минимальная длина — 8 символов.",
            ),
            "continue" => lang.text("Continue", "Продолжить"),
            "already" => lang.text("Already have an account?", "Уже есть учётная запись?"),
            "sign-in" => lang.text("Sign in", "Войти"),
            "reveal" => lang.text("Reveal password", "Показать пароль"),
            "hide" => lang.text("Hide password", "Скрыть пароль"),
            "first-value" => &input.first_name,
            "last-value" => &input.last_name,
            "username-value" => &input.username,
            "email-value" => &input.email,
            _ => unreachable!("unknown registration form marker"),
        };
        body.push_str(&view::escape(value));
        rest = tail;
    }
    body.push_str(rest);
    let notice = error
        .map(|msg| format!("<p role=\"alert\">{}</p>", view::escape(msg)))
        .unwrap_or_default();
    view::response(
        if error.is_some() {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::OK
        },
        view::frame(lang, &body, title, &notice),
    )
}
#[derive(Deserialize)]
pub struct SignupPage {
    invite_email: Option<String>,
}

pub async fn new(
    State(app): State<App>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<SignupPage>,
) -> WebResult<Response> {
    if !signup_enabled(&app.db).await? {
        return Err(crate::access::missing());
    }
    Ok(page(
        Language::preferred(&headers),
        &Signup {
            email: query
                .invite_email
                .filter(|email| super::valid_email(email))
                .unwrap_or_default(),
            ..Signup::default()
        },
        None,
    ))
}
pub(crate) fn valid_person_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}
pub async fn submit(
    State(app): State<App>,
    headers: HeaderMap,
    Form(mut input): Form<Signup>,
) -> WebResult<Response> {
    if !signup_enabled(&app.db).await? {
        return Err(crate::access::missing());
    }
    if !same_origin(&app, &headers) {
        return Err(WebError(
            StatusCode::FORBIDDEN,
            "A same-origin form is required",
        ));
    }
    let lang = Language::preferred(&headers);
    input.username = input.username.trim().to_ascii_lowercase();
    input.email = input.email.trim().to_owned();
    input.first_name = input.first_name.trim().to_owned();
    input.last_name = input.last_name.trim().to_owned();
    let trial = trial();
    if !valid_name(&input.username)
        || (!trial
            && (!super::valid_email(&input.email)
                || !valid_person_name(&input.first_name)
                || !valid_person_name(&input.last_name)))
        || input.password.chars().count() < minimum_password_length(&app.db).await?
        || input.password.len() > 1024
        || input.password.contains(['\0', '\n', '\r'])
    {
        return Ok(page(
            lang,
            &input,
            Some(lang.text(
                "Please check your registration details.",
                "Проверьте данные для регистрации.",
            )),
        ));
    }
    let hash = password_hash(std::mem::take(&mut input.password)).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    if trial {
        // Never attach an unverified email or consume a pending application.
        lock_username(&mut tx, &input.username).await?;
        sqlx::query("SELECT FROM instance_settings WHERE singleton AND signup_enabled FOR UPDATE")
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?
            .ok_or_else(crate::access::missing)?;
        let busy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM accounts WHERE created_at > clock_timestamp()-interval '1 minute' OFFSET 19)"
        ).fetch_one(&mut *tx).await.map_err(internal)?;
        if busy {
            return Err(WebError(
                StatusCode::TOO_MANY_REQUESTS,
                "Please retry in a minute",
            ));
        }
        let (_, digest) = crate::access::random_credential("fg_");
        let created = match sqlx::query(
            "INSERT INTO accounts(username,display_name,password_hash,token_digest,projects_limit)
             SELECT $1,$1,$2,$3,least(10,forge_default_projects_limit())
             WHERE NOT EXISTS(SELECT FROM account_registrations WHERE username=$1)",
        )
        .bind(&input.username)
        .bind(hash)
        .bind(digest.as_slice())
        .execute(&mut *tx)
        .await
        {
            Ok(result) => result.rows_affected(),
            // The account trigger also reserves a namespace, shared with groups.
            Err(e)
                if e.as_database_error()
                    .is_some_and(|db| db.is_unique_violation()) =>
            {
                0
            }
            Err(e) => return Err(internal(e)),
        };
        if created == 0 {
            return Ok(page(
                lang,
                &input,
                Some(lang.text(
                    "Username has already been taken.",
                    "Имя пользователя уже занято.",
                )),
            ));
        }
        tx.commit().await.map_err(internal)?;
        return Ok(view::login_notice(
            lang,
            &super::login_csrf::Form::new(&app, &headers),
            lang.text(
                "Account created. Sign in with your username and password.",
                "Аккаунт создан. Войдите по логину и паролю.",
            ),
            StatusCode::OK,
        ));
    }
    lock_identity(&mut tx, &input.username, &input.email).await?;
    let inserted=sqlx::query("INSERT INTO account_registrations(username,email,first_name,last_name,password_hash)
        SELECT $1,$2,$3,$4,$5 WHERE NOT EXISTS(SELECT FROM accounts WHERE username=$1 OR lower(primary_email)=lower($2))
        AND NOT EXISTS(SELECT FROM account_secondary_emails WHERE lower(email)=lower($2)
          AND (confirmed_at IS NOT NULL OR created_at > clock_timestamp()-interval '3 days'))
        ON CONFLICT DO NOTHING").bind(&input.username).bind(&input.email).bind(&input.first_name).bind(&input.last_name).bind(hash)
        .execute(&mut *tx).await.map_err(internal)?.rows_affected();
    tx.commit().await.map_err(internal)?;
    if inserted == 0 {
        return Ok(page(
            lang,
            &input,
            Some(lang.text(
                "Username or email has already been taken.",
                "Имя пользователя или адрес уже заняты.",
            )),
        ));
    }
    Ok(view::login_notice(
        lang,
        &super::login_csrf::Form::new(&app, &headers),
        lang.text(
            "You have signed up successfully. However, we could not sign you in because your account is awaiting approval from your GitCrab administrator.",
            "Вы зарегистрировались. Войти можно будет после одобрения администратором GitCrab.",
        ),
        StatusCode::OK,
    ))
}

// Reservations and administrative creates must agree on username and email uniqueness
// even though pending sign-ups and active accounts live in separate tables.
pub(crate) async fn lock_username(db: &mut sqlx::PgConnection, user: &str) -> WebResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(41031,hashtext($1))")
        .bind(user)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

pub(crate) async fn lock_identity(
    db: &mut sqlx::PgConnection,
    user: &str,
    email: &str,
) -> WebResult<()> {
    lock_username(db, user).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(41032,hashtext(lower($1)))")
        .bind(email)
        .execute(db)
        .await
        .map_err(internal)?;
    Ok(())
}

pub(crate) async fn password_hash(password: String) -> WebResult<String> {
    let permit = PASSWORD_WORK
        .try_acquire()
        .map_err(|_| WebError(StatusCode::TOO_MANY_REQUESTS, "Please retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|_| anyhow::anyhow!("could not hash password"))
    })
    .await
    .map_err(internal)?
    .map_err(internal)
}

pub async fn approve(db: &PgPool, user: &str) -> Result<()> {
    let mut tx = db.begin().await?;
    // This bootstrap token is never delivered. Existing CLI token rotation remains available to operators.
    let (_, digest) = crate::access::random_credential("fg_");
    let rows=sqlx::query("WITH approval AS (
      DELETE FROM account_registrations WHERE username=$1 RETURNING username,email,first_name,last_name,password_hash
    ) INSERT INTO accounts(username,primary_email,display_name,password_hash,token_digest)
      SELECT username,email,first_name || ' ' || last_name,password_hash,$2 FROM approval")
      .bind(user).bind(digest.as_slice()).execute(&mut *tx).await.context("could not approve registration")?.rows_affected();
    ensure!(rows == 1, "no pending registration for this username");
    tx.commit().await?;
    Ok(())
}

pub async fn reject(db: &PgPool, user: &str) -> Result<()> {
    let changed = sqlx::query("DELETE FROM account_registrations WHERE username=$1")
        .bind(user)
        .execute(db)
        .await?
        .rows_affected();
    ensure!(changed == 1, "no pending registration for this username");
    Ok(())
}
pub async fn list(db: &PgPool) -> Result<()> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT username,email FROM account_registrations ORDER BY created_at,username",
    )
    .fetch_all(db)
    .await?;
    for (user, email) in rows {
        println!("{user}\t{email}");
    }
    Ok(())
}
