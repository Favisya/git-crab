use crate::{
    App,
    access::{self, WebError, WebResult, internal, random_credential},
    sessions, web,
};
use axum::{
    Form, Json, Router,
    extract::{DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use url::Url;

pub(crate) mod applications;

const AUTHORIZE: &str = "/oauth/authorize";
const NO_STORE: [(header::HeaderName, &str); 2] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::PRAGMA, "no-cache"),
];
pub(crate) const SCOPES: &[&str] = &[
    "api",
    "read_api",
    "read_user",
    "read_repository",
    "write_repository",
    "read_registry",
    "write_registry",
];

struct Failure(Box<Response>);

impl Failure {
    fn new(response: impl IntoResponse) -> Self {
        Self(Box::new(response.into_response()))
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        *self.0
    }
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(AUTHORIZE, get(prompt).post(approve))
        .route("/oauth/token", post(exchange))
        .route("/oauth/revoke", post(revoke))
        .route("/oauth/token/info", get(info))
        .layer(DefaultBodyLimit::max(16 * 1024))
}

#[derive(sqlx::FromRow)]
struct Client {
    id: i64,
    name: String,
    redirect_uris: Vec<String>,
    scopes: Vec<String>,
    confidential: bool,
}

async fn authorization_client(db: &PgPool, id: &str) -> WebResult<Client> {
    sqlx::query_as("SELECT id,name,redirect_uris,scopes,confidential FROM oauth_applications WHERE client_id=$1")
        .bind(id).fetch_optional(db).await.map_err(internal)?.ok_or(WebError(StatusCode::BAD_REQUEST,"Invalid OAuth client"))
}

#[derive(Deserialize)]
struct Authorize {
    client_id: String,
    redirect_uri: String,
    response_type: String,
    scope: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
}

impl Authorize {
    fn redirect(&self, client: &Client) -> WebResult<Url> {
        if !client.redirect_uris.contains(&self.redirect_uri) {
            return Err(WebError(
                StatusCode::BAD_REQUEST,
                "Invalid OAuth redirect URI",
            ));
        }
        Url::parse(&self.redirect_uri).map_err(internal)
    }

    fn scopes(&self, client: &Client) -> Result<Vec<String>, &'static str> {
        if self.response_type != "code" {
            return Err("unsupported_response_type");
        }
        match (&self.code_challenge, self.code_challenge_method.as_deref()) {
            (Some(value), Some("S256"))
                if value.len() == 43
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) => {}
            (None, None) if client.confidential => {}
            _ => return Err("invalid_request"),
        }
        let requested: Vec<String> = self.scope.as_deref().map_or_else(
            || client.scopes.clone(),
            |scope| scope.split_ascii_whitespace().map(str::to_owned).collect(),
        );
        if requested.is_empty() || requested.iter().any(|scope| !client.scopes.contains(scope)) {
            return Err("invalid_scope");
        }
        Ok(requested)
    }

    fn reply(&self, mut uri: Url, key: &str, value: &str) -> Response {
        let mut query = uri.query_pairs_mut();
        query.append_pair(key, value);
        if let Some(state) = &self.state {
            query.append_pair("state", state);
        }
        drop(query);
        (StatusCode::FOUND, NO_STORE, Redirect::to(uri.as_str())).into_response()
    }
}

async fn browser(app: &App, headers: &HeaderMap, uri: &Uri) -> Result<(String, [u8; 32]), Failure> {
    let session = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("ForgeSession "));
    if !session {
        return Err(Failure::new(sessions::redirect_to_login(app, uri)));
    }
    match access::authenticated_token(&app.db, headers).await {
        Ok(session) => Ok(session),
        Err(WebError(StatusCode::UNAUTHORIZED, _)) => {
            Err(Failure::new(sessions::redirect_to_login(app, uri)))
        }
        Err(error) => Err(Failure::new(error)),
    }
}

fn scope_description(scope: &str) -> String {
    let (title, description) = match scope {
        "read_user" => (
            "Read your personal information",
            "Grants read-only access to your profile through the /user API endpoint, which includes username, public email, and full name. Also grants access to read-only API endpoints under /users.",
        ),
        "api" => (
            "Access the API on your behalf",
            "Grants complete read/write access to the API, including all groups and projects, the container registry, the dependency proxy, and the package registry.",
        ),
        "read_api" => (
            "Read Api",
            "Grants read access to the API, including all groups and projects, the container registry, and the package registry.",
        ),
        "read_repository" => (
            "Allows read-only access to the repository",
            "Grants read-only access to repositories on private projects using Git-over-HTTP or the Repository Files API.",
        ),
        "write_repository" => (
            "Allows read-write access to the repository",
            "Grants read-write access to repositories on private projects using Git-over-HTTP (not using the API).",
        ),
        "read_registry" => (
            "Read the container registry",
            "Grants read-only access to the container registry on private projects.",
        ),
        "write_registry" => (
            "Write to the container registry",
            "Grants write access to the container registry on private projects.",
        ),
        _ => return web::escape(scope),
    };
    format!(
        include_str!("../web/settings/oauth_scope.html"),
        title = title,
        description = description
    )
}

async fn prompt(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(input): Query<Authorize>,
) -> Result<Response, Failure> {
    let client = authorization_client(&app.db, &input.client_id)
        .await
        .map_err(Failure::new)?;
    let redirect = input.redirect(&client).map_err(Failure::new)?;
    let scopes = match input.scopes(&client) {
        Ok(scopes) => scopes,
        Err(error) => return Ok(input.reply(redirect, "error", error)),
    };
    let (actor, _) = browser(&app, &headers, &uri).await?;
    let (account_id,display_name,admin): (i64,String,bool) = sqlx::query_as(
        "SELECT api_id,coalesce(display_name,username),instance_admin FROM accounts WHERE username=$1"
    ).bind(&actor).fetch_one(&app.db).await.map_err(oauth_db)?;
    let mut fields = String::new();
    for (name, value) in [
        ("client_id", Some(input.client_id.as_str())),
        ("redirect_uri", Some(input.redirect_uri.as_str())),
        ("response_type", Some(input.response_type.as_str())),
        ("scope", input.scope.as_deref()),
        ("state", input.state.as_deref()),
        ("code_challenge", input.code_challenge.as_deref()),
        (
            "code_challenge_method",
            input.code_challenge_method.as_deref(),
        ),
    ] {
        if let Some(value) = value {
            fields.push_str(&format!(
                r#"<input type="hidden" name="{name}" value="{}">"#,
                web::escape(value)
            ));
        }
    }
    let name = web::escape(&client.name);
    let warning = if admin {
        format!(
            "You are an administrator. Authorizing <strong>{name}</strong> will let it act as an administrator. Only continue if you trust this application."
        )
    } else {
        format!("Make sure you trust <strong>{name}</strong> before authorizing.")
    };
    let body = format!(
        include_str!("../web/settings/oauth_authorize.html"),
        name = name,
        fields = fields,
        brand = web::brand::current().name_html(),
        account_id = account_id,
        display_name = web::escape(&display_name),
        username = web::escape(&actor),
        warning = warning,
        scopes = scopes
            .iter()
            .map(|s| scope_description(s))
            .collect::<String>(),
        domain = web::escape(redirect.host_str().unwrap_or(redirect.scheme())),
    );
    let mut response = crate::v4::web_repository::stock_shell::application(
        &app,
        &headers,
        &uri,
        web::Content {
            title: "Authorization required".into(),
            body,
            guest: false,
            assets: String::new(),
            lang: sessions::page_locale(&headers),
        },
    )
    .await
    .map_err(Failure::new)?;
    let policy = response
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            Failure::new(internal(
                "OAuth page is missing its content security policy",
            ))
        })?;
    // Chromium applies form-action to redirects reached by submitting the consent form.
    let allowed = format!(
        "form-action 'self' {};",
        redirect.origin().ascii_serialization()
    );
    let policy = policy.replace("form-action 'self';", &allowed);
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_str(&policy)
            .map_err(internal)
            .map_err(Failure::new)?,
    );
    Ok(response)
}

#[derive(Deserialize)]
struct Consent {
    #[serde(flatten)]
    authorize: Authorize,
    decision: String,
}

async fn approve(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Form(input): Form<Consent>,
) -> Result<Response, Failure> {
    let (actor, digest) = browser(&app, &headers, &uri).await?;
    if !sessions::same_origin(&app, &headers) {
        return Err(Failure::new(StatusCode::FORBIDDEN));
    }
    let input_auth = input.authorize;
    let client = authorization_client(&app.db, &input_auth.client_id)
        .await
        .map_err(Failure::new)?;
    let redirect = input_auth.redirect(&client).map_err(Failure::new)?;
    let scopes = match input_auth.scopes(&client) {
        Ok(scopes) => scopes,
        Err(error) => return Ok(input_auth.reply(redirect, "error", error)),
    };
    if input.decision != "authorize" {
        return Ok(input_auth.reply(redirect, "error", "access_denied"));
    }
    let (code, code_digest) = random_credential("");
    let mut tx = app.db.begin().await.map_err(oauth_db)?;
    access::lock_token(&mut tx, &actor, &digest)
        .await
        .map_err(Failure::new)?;
    sqlx::query("DELETE FROM oauth_authorization_codes WHERE expires_at<=statement_timestamp()")
        .execute(&mut *tx)
        .await
        .map_err(oauth_db)?;
    sqlx::query("INSERT INTO oauth_authorization_codes(digest,application_id,username,redirect_uri,scopes,challenge)
        VALUES($1,$2,$3,$4,$5,$6)")
        .bind(code_digest.as_slice()).bind(client.id).bind(&actor).bind(&input_auth.redirect_uri)
        .bind(scopes).bind(&input_auth.code_challenge).execute(&mut *tx).await.map_err(oauth_db)?;
    tx.commit().await.map_err(oauth_db)?;
    Ok(input_auth.reply(redirect, "code", &code))
}

#[derive(Deserialize)]
struct Exchange {
    client_id: Option<String>,
    client_secret: Option<String>,
    grant_type: String,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    scope: Option<String>,
}

fn oauth_error(status: StatusCode, error: &str) -> Failure {
    Failure::new((status, NO_STORE, Json(json!({"error":error}))))
}

fn oauth_db(error: sqlx::Error) -> Failure {
    internal(error);
    oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error")
}

fn invalid_grant() -> Failure {
    oauth_error(StatusCode::BAD_REQUEST, "invalid_grant")
}

async fn authenticated_client(
    db: &mut PgConnection,
    headers: &HeaderMap,
    id: Option<String>,
    secret: Option<String>,
) -> Result<i64, Failure> {
    let denied = || oauth_error(StatusCode::UNAUTHORIZED, "invalid_client");
    let (id, secret) = if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Basic "))
    {
        let decoded = String::from_utf8(STANDARD.decode(value).map_err(|_| denied())?)
            .map_err(|_| denied())?;
        let (id, secret) = decoded.split_once(':').ok_or_else(denied)?;
        (Some(id.to_owned()), Some(secret.to_owned()))
    } else {
        (id, secret)
    };
    let digest = secret.map(|value| Sha256::digest(value.as_bytes()).to_vec());
    sqlx::query_scalar(
        "SELECT id FROM oauth_applications WHERE client_id=$1
        AND (NOT confidential OR secret_digest=$2) FOR SHARE",
    )
    .bind(id)
    .bind(digest)
    .fetch_optional(db)
    .await
    .map_err(oauth_db)?
    .ok_or_else(denied)
}

fn verifies(challenge: Option<&str>, verifier: Option<&str>) -> bool {
    match (challenge, verifier) {
        (None, None) => true,
        (Some(challenge), Some(verifier))
            if (43..=128).contains(&verifier.len())
                && verifier
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)) =>
        {
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge
        }
        _ => false,
    }
}

async fn exchange(
    State(app): State<App>,
    headers: HeaderMap,
    Form(input): Form<Exchange>,
) -> Result<Response, Failure> {
    let mut tx = app.db.begin().await.map_err(oauth_db)?;
    let client =
        authenticated_client(&mut tx, &headers, input.client_id, input.client_secret).await?;
    let (owner, scopes) = match input.grant_type.as_str() {
        "authorization_code" => {
            let code = Sha256::digest(input.code.ok_or_else(invalid_grant)?.as_bytes());
            let (owner,scopes,challenge):(String,Vec<String>,Option<String>)=sqlx::query_as(
                "DELETE FROM oauth_authorization_codes WHERE digest=$1 AND application_id=$2 AND redirect_uri=$3
                AND expires_at>statement_timestamp() RETURNING username,scopes,challenge")
                .bind(code.as_slice()).bind(client).bind(input.redirect_uri).fetch_optional(&mut *tx).await.map_err(oauth_db)?.ok_or_else(invalid_grant)?;
            if !verifies(challenge.as_deref(), input.code_verifier.as_deref()) {
                return Err(invalid_grant());
            }
            (owner, scopes)
        }
        "refresh_token" => {
            let key = Sha256::digest(input.refresh_token.ok_or_else(invalid_grant)?.as_bytes());
            let (owner,previous):(String,Vec<String>)=sqlx::query_as(
                "DELETE FROM oauth_grants WHERE refresh_digest=$1 AND application_id=$2 RETURNING username,scopes")
                .bind(key.as_slice()).bind(client).fetch_optional(&mut *tx).await.map_err(oauth_db)?.ok_or_else(invalid_grant)?;
            let scopes = match input.scope {
                None => previous,
                Some(scope) => {
                    let requested: Vec<String> =
                        scope.split_ascii_whitespace().map(str::to_owned).collect();
                    if requested.is_empty()
                        || requested.iter().any(|scope| !previous.contains(scope))
                    {
                        return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_scope"));
                    }
                    requested
                }
            };
            (owner, scopes)
        }
        _ => {
            return Err(oauth_error(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
            ));
        }
    };
    sqlx::query("SELECT FROM accounts WHERE username=$1 AND NOT blocked FOR SHARE")
        .bind(&owner)
        .fetch_optional(&mut *tx)
        .await
        .map_err(oauth_db)?
        .ok_or_else(invalid_grant)?;
    let (token, digest) = random_credential("gloas-");
    let (refresh, refresh_digest) = random_credential("glort-");
    let created: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO oauth_grants(digest,refresh_digest,application_id,username,scopes)
        VALUES($1,$2,$3,$4,$5) RETURNING created_at",
    )
    .bind(digest.as_slice())
    .bind(refresh_digest.as_slice())
    .bind(client)
    .bind(owner)
    .bind(&scopes)
    .fetch_one(&mut *tx)
    .await
    .map_err(oauth_db)?;
    tx.commit().await.map_err(oauth_db)?;
    Ok((NO_STORE,Json(json!({"access_token":token,"token_type":"Bearer","expires_in":7200,"refresh_token":refresh,"scope":scopes.join(" "),"created_at":created.timestamp()}))).into_response())
}

#[derive(Deserialize)]
struct Revoke {
    client_id: Option<String>,
    client_secret: Option<String>,
    token: String,
}

async fn revoke(
    State(app): State<App>,
    headers: HeaderMap,
    Form(input): Form<Revoke>,
) -> Result<Response, Failure> {
    let mut tx = app.db.begin().await.map_err(oauth_db)?;
    let client =
        authenticated_client(&mut tx, &headers, input.client_id, input.client_secret).await?;
    let digest = Sha256::digest(input.token.as_bytes());
    sqlx::query(
        "DELETE FROM oauth_grants WHERE application_id=$1 AND (digest=$2 OR refresh_digest=$2)",
    )
    .bind(client)
    .bind(digest.as_slice())
    .execute(&mut *tx)
    .await
    .map_err(oauth_db)?;
    tx.commit().await.map_err(oauth_db)?;
    Ok((NO_STORE, Json(json!({}))).into_response())
}

async fn info(State(app): State<App>, headers: HeaderMap) -> Result<Response, Failure> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, value)| value)
        .ok_or_else(|| oauth_error(StatusCode::UNAUTHORIZED, "invalid_token"))?;
    let key = Sha256::digest(token.as_bytes());
    let (owner, client, scopes, created, expires): (
        i64,
        String,
        Vec<String>,
        DateTime<Utc>,
        DateTime<Utc>,
    ) = sqlx::query_as(
        "SELECT u.api_id,a.client_id,g.scopes,g.created_at,g.expires_at FROM oauth_grants g
        JOIN accounts u ON u.username=g.username JOIN oauth_applications a ON a.id=g.application_id
        WHERE NOT u.blocked AND g.digest=$1 AND g.expires_at>statement_timestamp()",
    )
    .bind(key.as_slice())
    .fetch_optional(&app.db)
    .await
    .map_err(oauth_db)?
    .ok_or_else(|| oauth_error(StatusCode::UNAUTHORIZED, "invalid_token"))?;
    Ok((
        NO_STORE,
        Json(
            json!({"resource_owner_id":owner,"application":{"uid":client},"scope":scopes,
        "expires_in":(expires-Utc::now()).num_seconds().max(0),"created_at":created.timestamp()}),
        ),
    )
        .into_response())
}
