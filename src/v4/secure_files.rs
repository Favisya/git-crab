pub(crate) mod import;

use super::{Pagination, bad_request, ci_job_token_scope, environment_access::Access};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
    ci::secrets::{Key, Scope},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, OriginalUri, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use uuid::Uuid;

const LIMIT: usize = 5 * 1024 * 1024;

#[derive(sqlx::FromRow)]
struct SecureFile {
    id: i64,
    name: String,
    checksum: Vec<u8>,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    metadata: Option<Value>,
}

impl SecureFile {
    fn value(self) -> Value {
        let checksum = data_encoding::HEXLOWER.encode(&self.checksum);
        let extension = std::path::Path::new(&self.name)
            .extension()
            .and_then(|ext| ext.to_str())
            .filter(|ext| !ext.is_empty());
        let stamp = |time: DateTime<Utc>| time.to_rfc3339_opts(SecondsFormat::Millis, true);
        json!({
            "id": self.id, "name": self.name, "checksum": checksum,
            "checksum_algorithm": "sha256", "created_at": stamp(self.created_at),
            "expires_at": self.expires_at.map(stamp), "metadata": self.metadata,
            "file_extension": extension,
        })
    }
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/projects/{id}/secure_files",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(LIMIT + 65536)),
        )
        .route(
            "/projects/{id}/secure_files/{file}",
            get(detail).delete(remove),
        )
        .route("/projects/{id}/secure_files/{file}/download", get(download))
        .route_layer(middleware::from_fn(ci_job_token_scope::job_token_query))
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && !matches!(name, "." | "..")
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

fn cache_private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn serialize_writes(db: &mut PgConnection, project: Uuid) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,236))")
        .bind(project)
        .execute(db)
        .await?;
    Ok(())
}

fn seal(key: &Key, project: Uuid, file: i64, name: &str, data: &[u8]) -> anyhow::Result<Vec<u8>> {
    key.seal_bytes(project, name, Scope::SecureFile(file), data)
}

async fn list(
    State(app): State<App>,
    Path(path): Path<String>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(pagination): Query<Pagination>,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &path, Permission::Write).await?;
    let page = pagination.validate()?;
    let mut db = access
        .read_transaction(&app, &path, Permission::Write)
        .await?;
    let project = access.ctx.project.id;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ci_secure_files WHERE project_id=$1 AND ciphertext IS NOT NULL",
    )
    .bind(project)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)?;
    let rows: Vec<SecureFile> = sqlx::query_as(
        "SELECT id,name,checksum,created_at,expires_at,metadata FROM ci_secure_files
         WHERE project_id=$1 AND ciphertext IS NOT NULL ORDER BY created_at DESC,id DESC LIMIT $2 OFFSET $3",
    )
    .bind(project)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *db)
    .await
    .map_err(internal)?;
    db.commit().await.map_err(internal)?;
    let response = page.response(
        &app.origin,
        &uri,
        rows.into_iter().map(SecureFile::value).collect(),
        count as u64,
    )?;
    Ok(cache_private(response))
}

async fn detail(
    State(app): State<App>,
    Path((path, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &path, Permission::Write).await?;
    let mut db = access
        .read_transaction(&app, &path, Permission::Write)
        .await?;
    let row: SecureFile = sqlx::query_as(
        "SELECT id,name,checksum,created_at,expires_at,metadata FROM ci_secure_files
         WHERE project_id=$1 AND id=$2 AND ciphertext IS NOT NULL",
    )
    .bind(access.ctx.project.id)
    .bind(id)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    db.commit().await.map_err(internal)?;
    Ok(cache_private(Json(row.value()).into_response()))
}

async fn download(
    State(app): State<App>,
    Path((path, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &path, Permission::Write).await?;
    let mut db = access
        .read_transaction(&app, &path, Permission::Write)
        .await?;
    let project = access.ctx.project.id;
    let (name, checksum, ciphertext): (String, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT name,checksum,ciphertext FROM ci_secure_files
         WHERE project_id=$1 AND id=$2 AND ciphertext IS NOT NULL",
    )
    .bind(project)
    .bind(id)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    let bytes = app
        .ci_key
        .open_bytes(project, &name, Scope::SecureFile(id), &ciphertext)
        .map_err(internal)?;
    if Sha256::digest(&bytes).as_slice() != checksum.as_slice() {
        return Err(internal("secure file checksum mismatch"));
    }
    db.commit().await.map_err(internal)?;
    let disposition = if name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        format!("attachment; filename={name}")
    } else {
        let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        format!(
            "attachment; filename*=UTF-8''{}",
            encoded.replace('+', "%20")
        )
    };
    Ok(cache_private(
        (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, disposition.as_str()),
            ],
            bytes,
        )
            .into_response(),
    ))
}

async fn create(
    State(app): State<App>,
    Path(path): Path<String>,
    headers: HeaderMap,
    mut form: Multipart,
) -> WebResult<Response> {
    let access = Access::load(&app, &headers, &path, Permission::Maintain).await?;
    let mut name = None;
    let mut bytes = None;
    while let Some(field) = form.next_field().await.map_err(form_error)? {
        match field.name() {
            Some("name") if name.is_none() => name = Some(field.text().await.map_err(form_error)?),
            Some("file") if bytes.is_none() && field.file_name().is_some() => {
                bytes = Some(field.bytes().await.map_err(form_error)?);
            }
            _ => return Err(bad_request("Expected one name and one file")),
        }
    }
    let name = name
        .filter(|name| valid_name(name))
        .ok_or_else(|| bad_request("name is invalid"))?;
    let bytes = bytes
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| bad_request("file is missing"))?;
    if bytes.len() >= LIMIT {
        return Err(WebError(StatusCode::PAYLOAD_TOO_LARGE, "File is too large"));
    }
    let project = access.ctx.project.id;
    let mut db = access
        .transaction(&app, &path, Permission::Maintain)
        .await?;
    serialize_writes(&mut db, project).await.map_err(internal)?;
    let (next, count): (i64, i64) = sqlx::query_as(
        "SELECT coalesce(max(id),0)+1,count(ciphertext) FROM ci_secure_files WHERE project_id=$1",
    )
    .bind(project)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)?;
    if count >= 100 {
        return Err(bad_request("Secure files limit exceeded"));
    }
    let ciphertext = seal(&app.ci_key, project, next, &name, &bytes).map_err(internal)?;
    let row: Option<SecureFile> = sqlx::query_as(
        "INSERT INTO ci_secure_files(project_id,id,name,checksum,ciphertext) VALUES($1,$2,$3,$4,$5)
         ON CONFLICT DO NOTHING RETURNING id,name,checksum,created_at,expires_at,metadata",
    )
    .bind(project)
    .bind(next)
    .bind(name)
    .bind(Sha256::digest(bytes).as_slice())
    .bind(ciphertext)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?;
    let Some(row) = row else {
        return Ok(cache_private(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"message":{"name":["has already been taken"]}})),
            )
                .into_response(),
        ));
    };
    db.commit().await.map_err(internal)?;
    Ok(cache_private(
        (StatusCode::CREATED, Json(row.value())).into_response(),
    ))
}

fn form_error(err: axum::extract::multipart::MultipartError) -> WebError {
    match err.status() {
        StatusCode::PAYLOAD_TOO_LARGE => {
            WebError(StatusCode::PAYLOAD_TOO_LARGE, "File is too large")
        }
        _ => bad_request("Invalid secure file upload"),
    }
}

async fn remove(
    State(app): State<App>,
    Path((path, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<StatusCode> {
    let access = Access::load(&app, &headers, &path, Permission::Maintain).await?;
    let mut db = access
        .transaction(&app, &path, Permission::Maintain)
        .await?;
    let project = access.ctx.project.id;
    serialize_writes(&mut db, project).await.map_err(internal)?;
    sqlx::query(
        "UPDATE ci_secure_files SET ciphertext=NULL WHERE project_id=$1 AND id=$2 AND ciphertext IS NOT NULL RETURNING id",
    )
    .bind(project)
    .bind(id)
    .fetch_optional(&mut *db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    db.commit().await.map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
}
