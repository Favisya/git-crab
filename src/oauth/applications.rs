use super::{NO_STORE, SCOPES};
use crate::{
    App,
    access::{WebResult, internal, missing, random_credential},
    v4::{admin_accounts, bad_request, input::Input},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/applications", get(list).post(create))
        .route("/applications/{id}", axum::routing::delete(remove))
}

#[derive(Deserialize)]
struct Create {
    name: String,
    redirect_uri: String,
    scopes: String,
    confidential: Option<bool>,
}

fn redirect(uri: &str) -> bool {
    let Ok(url) = Url::parse(uri) else {
        return false;
    };
    url.host().is_some()
        && matches!(url.scheme(), "https" | "http")
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Input(input): Input<Create>,
) -> WebResult<Response> {
    let mut tx = admin_accounts::admin_transaction(&app, &headers).await?;
    let name = input.name.trim();
    let uris: Vec<_> = input.redirect_uri.split_ascii_whitespace().collect();
    let scopes: Vec<_> = input.scopes.split_ascii_whitespace().collect();
    if name.is_empty()
        || name.chars().count() > 255
        || uris.is_empty()
        || uris.iter().any(|uri| !redirect(uri))
    {
        return Err(bad_request("Invalid application name or redirect URI"));
    }
    if scopes.is_empty() || scopes.iter().any(|scope| !SCOPES.contains(scope)) {
        return Err(bad_request("Unsupported OAuth scopes"));
    }
    let confidential = input.confidential.unwrap_or(true);
    let (client_id, _) = random_credential("");
    let (secret, digest) = random_credential("gloas-");
    let id:i64=sqlx::query_scalar("INSERT INTO oauth_applications(name,client_id,secret_digest,redirect_uris,scopes,confidential)
        VALUES($1,$2,$3,$4,$5,$6) RETURNING id")
        .bind(name).bind(&client_id).bind(digest.as_slice()).bind(&uris).bind(&scopes).bind(confidential)
        .fetch_one(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok((
        StatusCode::CREATED,
        NO_STORE,
        Json(
            json!({"id":id,"application_id":client_id,"application_name":name,
        "secret":secret,"callback_url":uris.join("\n"),"confidential":confidential}),
        ),
    )
        .into_response())
}

async fn list(State(app): State<App>, headers: HeaderMap) -> WebResult<Json<Vec<Value>>> {
    let mut tx = admin_accounts::admin_transaction(&app, &headers).await?;
    let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'application_name',name,'application_id',client_id,
        'callback_url',array_to_string(redirect_uris,E'\\n'),'confidential',confidential) FROM oauth_applications ORDER BY id")
        .fetch_all(&mut *tx).await.map_err(internal)?;
    Ok(Json(rows))
}

async fn remove(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> WebResult<StatusCode> {
    let mut tx = admin_accounts::admin_transaction(&app, &headers).await?;
    if sqlx::query("DELETE FROM oauth_applications WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?
        .rows_affected()
        == 0
    {
        return Err(missing());
    }
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
