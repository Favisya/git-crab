use super::{Actor, NewUser, Operation, UserUpdate, UserWriteError, actor, create, edit, instance};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    sessions::{redirect_to_login, same_origin},
    v4::bad_request,
    web::{auxiliary_page, escape},
};
use axum::{
    Form, Router,
    extract::{OriginalUri, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;
use serde::Deserialize;
use sqlx::PgConnection;
use std::{collections::HashMap, fmt::Write as _, sync::LazyLock};

const USERS: &str = "/admin/users";
const SETTINGS: &str = "/admin/application_settings/general";
const NAV: &str = r#"<nav aria-label="Admin area"><a href="/admin">Admin</a> · <a href="/admin/users">Users</a> · <a href="/admin/application_settings/general">Settings</a></nav>"#;
static CSRF_KEY: LazyLock<hmac::Key> =
    LazyLock::new(|| hmac::Key::new(hmac::HMAC_SHA256, &rand::random::<[u8; 32]>()));

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/admin", get(page))
        .route(USERS, get(page).post(submit))
        .route("/admin/users/new", get(page))
        .route(
            "/admin/users/{username}",
            get(page).post(submit).put(submit).patch(submit),
        )
        .route("/admin/users/{username}/edit", get(page))
        .route("/admin/users/{username}/block", post(submit).put(submit))
        .route("/admin/users/{username}/unblock", post(submit).put(submit))
        .route(SETTINGS, get(page).post(submit).put(submit).patch(submit))
}

#[derive(Deserialize)]
struct Search {
    search: Option<String>,
    filter: Option<String>,
    page: Option<u32>,
}

#[derive(sqlx::FromRow)]
struct User {
    api_id: i64,
    username: String,
    name: String,
    email: Option<String>,
    blocked: bool,
    can_create_group: bool,
    projects_limit: i32,
    external: Option<bool>,
    instance_admin: bool,
}

async fn user(conn: &mut PgConnection, name: &str) -> WebResult<User> {
    sqlx::query_as(
        "SELECT api_id,username,coalesce(display_name,username) AS name,primary_email AS email,
        blocked,can_create_group,projects_limit,external,instance_admin
        FROM accounts WHERE username=$1 AND NOT resource_bot",
    )
    .bind(name)
    .fetch_optional(conn)
    .await
    .map_err(internal)?
    .ok_or_else(missing)
}

async fn page(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(search): Query<Search>,
) -> WebResult<Response> {
    let (me, mut tx) = match actor(&app, &headers, Operation::BrowserAdmin).await {
        Err(WebError(StatusCode::UNAUTHORIZED, _)) => return Ok(redirect_to_login(&app, &uri)),
        other => other?,
    };
    let token = URL_SAFE_NO_PAD.encode(hmac::sign(&CSRF_KEY, &me.digest));
    let csrf = format!(r#"<input type="hidden" name="authenticity_token" value="{token}">"#);
    let mut body = String::from(NAV);
    match uri.path() {
        "/admin" => {
            let (total,blocked):(i64,i64)=sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE blocked) FROM accounts WHERE NOT resource_bot")
                .fetch_one(&mut *tx).await.map_err(internal)?;
            write!(body,r#"<h1>Admin area</h1><p><a href="{USERS}">Users ({total})</a> · <a href="{USERS}?filter=blocked">Blocked ({blocked})</a></p><h2>Recent administrative changes</h2><ol>"#).unwrap();
            type AuditEvent = (String, String, Option<i64>, Vec<String>, String);
            let events: Vec<AuditEvent> = sqlx::query_as(
                "SELECT actor,action,subject_id,fields,to_char(created_at AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI UTC')
                 FROM instance_admin_events ORDER BY id DESC LIMIT 25").fetch_all(&mut *tx).await.map_err(internal)?;
            for (who, action, id, fields, at) in events {
                let target = id.map(|n| format!("user #{n}")).unwrap_or_default();
                write!(
                    body,
                    "<li>{at} · {} · {} {target} {}</li>",
                    escape(&who),
                    escape(&action),
                    escape(&fields.join(", "))
                )
                .unwrap();
            }
            body.push_str("</ol>");
        }
        USERS => list(&mut tx, search, &mut body).await?,
        SETTINGS => {
            let row = instance::read(&mut tx).await?;
            write!(body,r#"<h1>General settings</h1><form action="{SETTINGS}" method="post">{csrf}<input type="hidden" name="_method" value="patch"><h2>Account and limit settings</h2>"#).unwrap();
            for (key, label, min, max) in [
                (
                    "default_projects_limit",
                    "Default projects limit",
                    0,
                    i32::MAX,
                ),
                ("minimum_password_length", "Minimum password length", 8, 128),
                (
                    "deletion_adjourned_period",
                    "Deletion protection period (days)",
                    1,
                    90,
                ),
            ] {
                write!(body,r#"<p><label>{label} <input id="application_setting_{key}" name="application_setting[{key}]" type="number" min="{min}" max="{max}" value="{}" required></label></p>"#,row[key]).unwrap();
            }
            for (key, label) in [
                (
                    "can_create_group",
                    "Allow new users to create top-level groups",
                ),
                (
                    "top_level_group_creation_enabled",
                    "Allow top-level group creation through the API",
                ),
                ("signup_enabled", "Sign-up enabled"),
            ] {
                checkbox(
                    &mut body,
                    "application_setting",
                    key,
                    label,
                    row[key] == true,
                );
            }
            body.push_str("<button type=submit>Save changes</button></form>");
        }
        "/admin/users/new" => {
            let settings = instance::read(&mut tx).await?;
            form(
                &mut body,
                &csrf,
                None,
                settings["default_projects_limit"]
                    .as_i64()
                    .unwrap_or_default() as i32,
                settings["can_create_group"] == true,
            );
        }
        path => {
            let (name, action) = resource(path)?;
            let account = user(&mut tx, name).await?;
            if action == "edit" {
                form(
                    &mut body,
                    &csrf,
                    Some(&account),
                    account.projects_limit,
                    account.can_create_group,
                );
            } else {
                detail(&mut body, &csrf, &account, &me);
            }
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(auxiliary_page(
        &headers,
        "Admin area",
        &body,
        false,
        &format!(r#"<meta name="csrf-token" content="{token}">"#),
    ))
}

fn resource(path: &str) -> WebResult<(&str, &str)> {
    let tail = path.strip_prefix("/admin/users/").ok_or_else(missing)?;
    Ok(tail.split_once('/').unwrap_or((tail, "")))
}
async fn list(conn: &mut PgConnection, search: Search, body: &mut String) -> WebResult<()> {
    let term = search.search.as_deref().unwrap_or_default();
    let page = search.page.unwrap_or(1).max(1);
    let filter = match search.filter.as_deref() {
        Some("active") => Some(false),
        Some("blocked") => Some(true),
        _ => None,
    };
    let rows:Vec<(String,String,bool)>=sqlx::query_as(
      "SELECT username,coalesce(display_name,username),blocked FROM accounts
       WHERE NOT resource_bot AND ($1::boolean IS NULL OR blocked=$1)
       AND (strpos(username,lower($2))>0 OR strpos(lower(display_name),lower($2))>0 OR lower(primary_email)=lower($2))
       ORDER BY api_id DESC LIMIT 21 OFFSET $3")
        .bind(filter).bind(term).bind((i64::from(page)-1)*20).fetch_all(conn).await.map_err(internal)?;
    write!(body,r#"<h1>Users</h1><p><a href="/admin/users/new">New user</a></p><form method="get" action="{USERS}"><label>Search users <input type="search" name="search" value="{}"></label> <button>Search</button></form><p><a href="{USERS}">All</a> · <a href="{USERS}?filter=active">Active</a> · <a href="{USERS}?filter=blocked">Blocked</a></p><ul>"#,escape(term)).unwrap();
    for (name, display, blocked) in rows.iter().take(20) {
        let state = if *blocked { "Blocked" } else { "Active" };
        write!(
            body,
            r#"<li><a href="{USERS}/{}">{}</a> @{} · {state}</li>"#,
            escape(name),
            escape(display),
            escape(name)
        )
        .unwrap();
    }
    body.push_str("</ul>");
    if rows.len() > 20 {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("search", term)
            .append_pair("filter", search.filter.as_deref().unwrap_or_default())
            .append_pair("page", &page.saturating_add(1).to_string())
            .finish();
        write!(
            body,
            r#"<a rel="next" href="{USERS}?{}">Next</a>"#,
            escape(&query)
        )
        .unwrap();
    }
    Ok(())
}

fn checkbox(body: &mut String, prefix: &str, key: &str, label: &str, checked: bool) {
    let checked = if checked { " checked" } else { "" };
    write!(body,r#"<p><input type="hidden" name="{prefix}[{key}]" value="0"><label><input id="{prefix}_{key}" type="checkbox" name="{prefix}[{key}]" value="1"{checked}> {label}</label></p>"#).unwrap();
}
fn form(body: &mut String, csrf: &str, account: Option<&User>, limit: i32, groups: bool) {
    let (title, path, method, button) = match account {
        None => ("New user", USERS.to_owned(), "post", "Create user"),
        Some(u) => (
            "Edit user",
            format!("{USERS}/{}", escape(&u.username)),
            "patch",
            "Save changes",
        ),
    };
    write!(body,r#"<h1>{title}</h1><form action="{path}" method="post">{csrf}<input type="hidden" name="_method" value="{method}"><h2>Account</h2><p><label>Name <input id="user_name" name="user[name]" value="{}" required></label></p>"#,account.map(|u|escape(&u.name)).unwrap_or_default()).unwrap();
    if account.is_none() {
        body.push_str(r#"<p><label>Username <input id="user_username" name="user[username]" required></label></p><p><label>Email <input id="user_email" type="email" name="user[email]" required></label></p><p>We will send a link to set the password.</p>"#);
    }
    write!(body,r#"<h2>Access</h2><p><label>Projects limit <input id="user_projects_limit" type="number" min="0" name="user[projects_limit]" value="{limit}" required></label></p>"#).unwrap();
    checkbox(
        body,
        "user",
        "can_create_group",
        "Can create top-level group",
        groups,
    );
    checkbox(
        body,
        "user",
        "external",
        "External",
        account.is_some_and(|u| u.external == Some(true)),
    );
    write!(body, r#"<button type="submit">{button}</button></form>"#).unwrap();
}
fn detail(body: &mut String, csrf: &str, u: &User, me: &Actor) {
    let name = escape(&u.username);
    let state = if u.blocked { "Blocked" } else { "Active" };
    let role = if u.instance_admin {
        "Administrator"
    } else {
        "Regular"
    };
    write!(body,r#"<h1>{}</h1><p>@{name} · {} · {state} · {role}</p><p>Projects limit {}</p><a href="{USERS}/{name}/edit">Edit</a>"#,escape(&u.name),escape(u.email.as_deref().unwrap_or_default()),u.projects_limit).unwrap();
    if me.user_id != u.api_id {
        let (action, label) = if u.blocked {
            ("unblock", "Unblock")
        } else {
            ("block", "Block")
        };
        write!(body,r#"<form method="post" action="{USERS}/{name}/{action}">{csrf}<input type="hidden" name="_method" value="put"><button type="submit">{label}</button></form>"#).unwrap();
    }
}

fn fields<T: serde::de::DeserializeOwned>(
    data: &HashMap<String, String>,
    prefix: &str,
) -> WebResult<T> {
    let mut raw = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in data {
        if let Some(field) = key.strip_prefix(prefix).and_then(|s| s.strip_suffix(']')) {
            raw.append_pair(field, value);
        }
    }
    serde_qs::Config::new()
        .use_form_encoding(true)
        .max_depth(1)
        .deserialize_str(&raw.finish())
        .map_err(|_| bad_request("Invalid admin form"))
}
async fn submit(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Form(data): Form<HashMap<String, String>>,
) -> Result<Response, UserWriteError> {
    let (me, mut tx) = actor(&app, &headers, Operation::BrowserAdmin).await?;
    if !same_origin(&app, &headers)
        || !data
            .get("authenticity_token")
            .and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
            .is_some_and(|v| hmac::verify(&CSRF_KEY, &me.digest, &v).is_ok())
    {
        return Err(WebError(StatusCode::FORBIDDEN, "Invalid admin form token").into());
    }
    let destination = match uri.path() {
        SETTINGS => {
            instance::change(&mut tx, &me, fields(&data, "application_setting[")?).await?;
            tx.commit().await.map_err(internal)?;
            SETTINGS.to_owned()
        }
        USERS => {
            let mut input: NewUser = fields(&data, "user[")?;
            input.skip_confirmation = true;
            input.reset_password = true;
            input.password = None;
            let created = create(&app, &me, tx, input).await?;
            format!(
                "{USERS}/{}",
                created["username"].as_str().ok_or_else(missing)?
            )
        }
        path => {
            let (name, action) = resource(path)?;
            let account = user(&mut tx, name).await?;
            if action.is_empty() {
                let input: UserUpdate = fields(&data, "user[")?;
                edit(&app, &me, &mut tx, account.api_id, input).await?;
            } else {
                instance::set_blocked(&mut tx, &me, account.api_id, action == "block").await?;
            }
            tx.commit().await.map_err(internal)?;
            format!("{USERS}/{name}")
        }
    };
    Ok((
        StatusCode::FOUND,
        [
            (header::LOCATION, destination),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
    )
        .into_response())
}
