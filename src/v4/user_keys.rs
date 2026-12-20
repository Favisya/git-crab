use super::{Pagination, input::Input, issues};
use crate::{
    App,
    access::{WebError, WebResult, authenticated_v4, identify_v4, internal, missing},
    ssh_keys::{self, FIELDS, Key, KeyId, NewKey},
};
use axum::{
    Json, Router,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::get,
};
use serde_json::Value;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/user/keys", get(list).post(create))
        .route("/user/keys/{number}", get(one).delete(remove))
}
async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(q): Query<Pagination>,
) -> WebResult<Response> {
    let user = identify_v4(&app.db, &headers).await?;
    let page = q.validate()?;
    let mut tx = issues::snapshot(&app.db).await?;
    let total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ssh_keys WHERE username=$1 AND NOT deploy")
            .bind(&user)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
    let keys = sqlx::query_as::<_, Key>(&format!(
        "SELECT {FIELDS} FROM ssh_keys WHERE username=$1 AND NOT deploy ORDER BY api_id LIMIT $2 OFFSET $3"
    ))
    .bind(user)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    page.response(
        &app.origin,
        &uri,
        keys.into_iter().map(Key::v4).collect(),
        total as u64,
    )
}
async fn one(
    State(app): State<App>,
    headers: HeaderMap,
    Path(n): Path<i64>,
) -> WebResult<Json<Value>> {
    let user = identify_v4(&app.db, &headers).await?;
    let key = sqlx::query_as::<_, Key>(&format!(
        "SELECT {FIELDS} FROM ssh_keys WHERE username=$1 AND api_id=$2 AND NOT deploy"
    ))
    .bind(user)
    .bind(n)
    .fetch_optional(&app.db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    Ok(Json(key.v4()))
}
async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Input(input): Input<NewKey>,
) -> WebResult<(StatusCode, Json<Value>)> {
    let (user, digest) = authenticated_v4(&app.db, &headers).await?;
    let key = ssh_keys::register(&app.db, &user, &digest, input)
        .await
        .map_err(|err| match err.0 {
            StatusCode::BAD_REQUEST | StatusCode::CONFLICT => {
                WebError(StatusCode::UNPROCESSABLE_ENTITY, err.1)
            }
            _ => err,
        })?;
    Ok((StatusCode::CREATED, Json(key.v4())))
}
async fn remove(
    State(app): State<App>,
    headers: HeaderMap,
    Path(n): Path<i64>,
) -> WebResult<StatusCode> {
    let (user, digest) = authenticated_v4(&app.db, &headers).await?;
    ssh_keys::delete(&app.db, &user, &digest, KeyId::Number(n)).await
}
