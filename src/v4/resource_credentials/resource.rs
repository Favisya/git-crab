use super::{NO_STORE, Scope, context};
use crate::{
    App,
    access::{PERSONAL_TOKEN_SCOPES, WebResult, internal, missing, random_credential},
    v4::{Pagination, admin_accounts, bad_request, input::NestedInput},
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{Days, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;

const BASE: &str = "FROM personal_access_tokens t JOIN resource_token_bots b ON b.username=t.username
    JOIN accounts a ON a.username=t.username WHERE b.project_id IS NOT DISTINCT FROM $1 AND b.namespace_id IS NOT DISTINCT FROM $2";

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/groups/{id}/access_tokens", get(list).post(create))
        .route("/projects/{id}/access_tokens", get(list).post(create))
        .route(
            "/groups/{id}/access_tokens/{token}",
            get(one).delete(remove),
        )
        .route(
            "/projects/{id}/access_tokens/{token}",
            get(one).delete(remove),
        )
        .route("/groups/{id}/access_tokens/{token}/rotate", post(rotate))
        .route("/projects/{id}/access_tokens/{token}/rotate", post(rotate))
}

fn details(mut token: Value, scope: Scope, level: i32) -> Value {
    token["access_level"] = json!(level);
    token["resource_id"] = json!(scope.api_id);
    token["resource_type"] = json!(if scope.project.is_some() {
        "project"
    } else {
        "group"
    });
    token
}

#[derive(sqlx::FromRow)]
struct Row {
    #[sqlx(flatten)]
    token: admin_accounts::Token,
    username: String,
    access_level: i32,
}

fn select() -> String {
    format!(
        "SELECT {}, {} AS active,t.username,b.access_level {BASE}",
        admin_accounts::FIELDS,
        admin_accounts::ACTIVE
    )
}

#[derive(Deserialize)]
struct Filter {
    #[serde(flatten)]
    page: Pagination,
    state: Option<String>,
    #[serde(default, deserialize_with = "crate::v4::optional_boolean")]
    revoked: Option<bool>,
}

async fn list(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    Query(input): Query<Filter>,
) -> WebResult<Response> {
    let (scope, mut tx) = context(&app, &method, &headers, &uri, &id).await?;
    let page = input.page.validate()?;
    let active = match input.state.as_deref() {
        None => None,
        Some("active") => Some(true),
        Some("inactive") => Some(false),
        _ => return Err(bad_request("Invalid token state")),
    };
    let predicate = format!(
        " AND ($3::boolean IS NULL OR {}=$3) AND ($4::boolean IS NULL OR (t.revoked_at IS NOT NULL)=$4)",
        admin_accounts::ACTIVE
    );
    let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) {BASE}{predicate}"))
        .bind(scope.project)
        .bind(scope.group)
        .bind(active)
        .bind(input.revoked)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "{}{predicate} ORDER BY t.id DESC LIMIT $5 OFFSET $6",
        select()
    ))
    .bind(scope.project)
    .bind(scope.group)
    .bind(active)
    .bind(input.revoked)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    page.response(
        &app.origin,
        &uri,
        rows.into_iter()
            .map(|row| details(row.token.json(), scope, row.access_level))
            .collect(),
        count as u64,
    )
}

#[derive(Deserialize)]
struct Create {
    name: String,
    scopes: Vec<String>,
    description: Option<String>,
    expires_at: Option<NaiveDate>,
    access_level: Option<i32>,
}

async fn create(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    NestedInput(mut input): NestedInput<Create>,
) -> WebResult<Response> {
    let (scope, mut tx) = context(&app, &method, &headers, &uri, &id).await?;
    let expiry = check_expiry(
        input
            .expires_at
            .ok_or_else(|| bad_request("expires_at is missing"))?,
    )?;
    let level = input.access_level.unwrap_or(40);
    let role = match level {
        10 => "guest",
        15 => "planner",
        20 => "reader",
        30 => "writer",
        40 | 50 => "maintainer",
        _ => return Err(bad_request("Invalid access level")),
    };
    if level > scope.level || (scope.project.is_some() && level == 50) {
        return Err(bad_request(
            "Access level exceeds the creating user's permissions",
        ));
    }
    let name = input.name.trim();
    let description = input.description.as_deref().unwrap_or_default();
    if name.is_empty()
        || name.chars().count() > 255
        || name.chars().any(char::is_control)
        || description.chars().count() > 255
    {
        return Err(bad_request("Invalid token name or description"));
    }
    if input.scopes.is_empty()
        || input
            .scopes
            .iter()
            .any(|scope| !PERSONAL_TOKEN_SCOPES.contains(&scope.as_str()))
    {
        return Err(bad_request("Unsupported token scopes"));
    }
    let mut seen = std::collections::HashSet::new();
    input.scopes.retain(|scope| seen.insert(scope.clone()));
    let (_, account_digest) = random_credential("");
    let kind = if scope.project.is_some() {
        "project"
    } else {
        "group"
    };
    let bot = format!(
        "{kind}_{}_bot_{}",
        scope.api_id,
        uuid::Uuid::new_v4().simple()
    );
    sqlx::query("INSERT INTO accounts(username,token_digest,resource_bot,display_name,external) VALUES($1,$2,true,$3,$4)")
        .bind(&bot).bind(account_digest.as_slice()).bind(name).bind(scope.external).execute(&mut *tx).await.map_err(internal)?;
    sqlx::query("INSERT INTO resource_token_bots(username,project_id,namespace_id,access_level) VALUES($1,$2,$3,$4)")
        .bind(&bot).bind(scope.project).bind(scope.group).bind(level).execute(&mut *tx).await.map_err(internal)?;
    if let Some(project) = scope.project {
        sqlx::query("INSERT INTO members(project_id,username,role) VALUES($1,$2,$3)")
            .bind(project)
            .bind(&bot)
            .bind(role)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    } else {
        sqlx::query(
            "INSERT INTO group_members(namespace_id,username,access_level) VALUES($1,$2,$3)",
        )
        .bind(scope.group)
        .bind(&bot)
        .bind(level)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    }
    let token =
        admin_accounts::issue_token(&mut tx, &bot, name, description, &input.scopes, expiry)
            .await?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        NO_STORE,
        Json(details(token, scope, level)),
    )
        .into_response())
}

fn check_expiry(date: NaiveDate) -> WebResult<NaiveDate> {
    let today = Utc::now().date_naive();
    if date <= today || date > today + Days::new(365) {
        return Err(bad_request(
            "Expiration date must be within the next 365 days",
        ));
    }
    Ok(date)
}

async fn load(db: &mut PgConnection, scope: Scope, id: i64, lock: bool) -> WebResult<Row> {
    let lock = if lock { " FOR UPDATE OF t" } else { "" };
    sqlx::query_as(&format!("{} AND t.id=$3{lock}", select()))
        .bind(scope.project)
        .bind(scope.group)
        .bind(id)
        .fetch_optional(db)
        .await
        .map_err(internal)?
        .ok_or_else(missing)
}

async fn one(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((id, token)): Path<(String, i64)>,
) -> WebResult<Response> {
    let (scope, mut tx) = context(&app, &method, &headers, &uri, &id).await?;
    let row = load(&mut tx, scope, token, false).await?;
    Ok(Json(details(row.token.json(), scope, row.access_level)).into_response())
}

async fn remove(
    State(app): State<App>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((id, token)): Path<(String, i64)>,
) -> WebResult<StatusCode> {
    let (scope, mut tx) = context(&app, &method, &headers, &uri, &id).await?;
    let row = load(&mut tx, scope, token, true).await?;
    revoke(&mut tx, row.token.id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn revoke(db: &mut PgConnection, id: i64) -> WebResult<()> {
    sqlx::query("UPDATE personal_access_tokens SET revoked_at=coalesce(revoked_at,clock_timestamp()) WHERE id=$1")
        .bind(id).execute(db).await.map_err(internal)?;
    Ok(())
}

#[derive(Deserialize, Default)]
struct Rotation {
    expires_at: Option<NaiveDate>,
}

async fn rotate(
    State(app): State<App>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    Path((id, token)): Path<(String, i64)>,
    Query(query): Query<Rotation>,
    request: Request,
) -> WebResult<Response> {
    let (scope, mut tx) = context(&app, &method, request.headers(), &uri, &id).await?;
    let input = if request
        .headers()
        .contains_key(axum::http::header::CONTENT_TYPE)
    {
        use axum::extract::FromRequest;
        crate::v4::input::Input::<Rotation>::from_request(request, &app)
            .await
            .map_err(|error| {
                crate::access::WebError(error.status(), "Invalid token rotation parameters")
            })?
            .0
    } else {
        Rotation::default()
    };
    let token = rotate_to(&mut tx, scope, token, input.expires_at.or(query.expires_at)).await?;
    tx.commit().await.map_err(internal)?;
    Ok((NO_STORE, Json(token)).into_response())
}

async fn rotate_to(
    db: &mut PgConnection,
    scope: Scope,
    id: i64,
    expires: Option<NaiveDate>,
) -> WebResult<Value> {
    let row = load(db, scope, id, true).await?;
    if !row.token.active {
        return Err(missing());
    }
    let expiry = check_expiry(expires.unwrap_or_else(|| Utc::now().date_naive() + Days::new(7)))?;
    revoke(db, id).await?;
    let token = admin_accounts::issue_token(
        db,
        &row.username,
        &row.token.name,
        row.token.description.as_deref().unwrap_or_default(),
        &row.token.scopes,
        expiry,
    )
    .await?;
    Ok(details(token, scope, row.access_level))
}
