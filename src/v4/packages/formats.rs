use super::{DownloadFile, LIMIT, auth, bad_request, legacy_sha1, protection, respond};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
};
use axum::{
    body::{Body, Bytes, to_bytes},
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) use auth::{named_download as read, named_upload as write};

pub(super) async fn challenge(response: Response) -> Response {
    use axum::{Json, http::header, response::IntoResponse};
    if response.status() != StatusCode::UNAUTHORIZED {
        return response;
    }
    (
        StatusCode::UNAUTHORIZED,
        [
            (
                header::WWW_AUTHENTICATE,
                "Basic realm=\"GitLab Packages Registry\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Json(serde_json::json!({"message":"401 Unauthorized"})),
    )
        .into_response()
}

pub(super) struct Artifact<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub version: &'a str,
    pub path: &'a str,
    pub data: &'a [u8],
    pub metadata: &'a Value,
    pub replace: bool,
}

fn too_large() -> WebError {
    WebError(
        StatusCode::PAYLOAD_TOO_LARGE,
        "Package file exceeds the upload limit",
    )
}

pub(super) async fn upload(
    app: &App,
    headers: &HeaderMap,
    id: &str,
    request: Request,
) -> WebResult<(auth::Grant, Bytes)> {
    let preliminary = write(app, headers, id).await?;
    let original = preliminary.project.id;
    preliminary.tx.commit().await.map_err(internal)?;
    // No locks across a network read. Recheck the token and project after the
    // last byte in case the uploader lost access or the project path moved.
    let data = to_bytes(request.into_body(), LIMIT)
        .await
        .map_err(|_| too_large())?;
    let grant = write(app, headers, id).await?;
    if grant.project.id != original {
        return Err(missing());
    }
    Ok((grant, data))
}

pub(super) async fn multipart(headers: &HeaderMap, data: Bytes) -> WebResult<Multipart> {
    let mut request = Request::new(Body::from(data));
    *request.headers_mut() = headers.clone();
    DefaultBodyLimit::max(LIMIT).apply(&mut request);
    Multipart::from_request(request, &())
        .await
        .map_err(|_| bad_request("Invalid multipart form"))
}

pub(super) async fn upsert(
    app: &App,
    access: &mut auth::Grant,
    kind: &str,
    name: &str,
    version: &str,
) -> WebResult<i64> {
    if name.is_empty()
        || name.len() > 1024
        || version.len() > 255
        || name.chars().chain(version.chars()).any(char::is_control)
    {
        return Err(bad_request("Invalid package name or version"));
    }
    protection::check_push(app, access, kind, name).await?;
    // Upsert takes the version lock before the duplicate check. A deletion
    // awaiting cleanup cannot be resurrected by a new publication.
    let package: i64 = sqlx::query_scalar(
        "INSERT INTO generic_packages(project_id,package_type,name,version,creator,status,latest_pipeline_id)
         VALUES($1,$2,$3,$4,$5,'default',$6)
         ON CONFLICT(project_id,package_type,name,version) WHERE status <> 'pending_destruction'
         DO UPDATE SET latest_pipeline_id=coalesce(EXCLUDED.latest_pipeline_id,generic_packages.latest_pipeline_id)
         WHERE generic_packages.status='default' RETURNING id")
        .bind(access.project.id).bind(kind).bind(name).bind(version)
        .bind((!access.actor.is_empty()).then_some(&access.actor)).bind(access.pipeline_id)
        .fetch_optional(&mut *access.tx).await.map_err(internal)?
        .ok_or_else(|| bad_request("Package is unavailable"))?;
    Ok(package)
}

pub(super) async fn publish(
    app: &App,
    access: &mut auth::Grant,
    file: Artifact<'_>,
) -> WebResult<i64> {
    let Artifact {
        kind,
        name,
        version,
        path,
        data,
        metadata,
        replace,
    } = file;
    if data.len() > LIMIT {
        return Err(too_large());
    }
    if path.len() > 1024
        || path.chars().any(char::is_control)
        || path.contains(['"', '\\'])
        || path.split('/').any(|v| matches!(v, "" | "." | ".."))
    {
        return Err(bad_request("Invalid package name, version or path"));
    }
    let package = upsert(app, access, kind, name, version).await?;
    if !replace && sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT FROM generic_package_files WHERE package_id=$1 AND path=$2 AND pending_delete_at IS NULL)")
        .bind(package).bind(path).fetch_one(&mut *access.tx).await.map_err(internal)? {
        return Err(bad_request(if kind == "pypi" {
            "400 Bad request - Validation failed: File name has already been taken"
        } else {
            "File name has already been taken"
        }));
    }
    insert(access, package, path, data, metadata).await?;
    Ok(package)
}

// The caller holds the version lock returned by upsert, has validated the
// file name and has checked the upload limit.
pub(super) async fn insert(
    access: &mut auth::Grant,
    package: i64,
    path: &str,
    data: &[u8],
    metadata: &Value,
) -> WebResult<i64> {
    sqlx::query_scalar(
        "INSERT INTO generic_package_files(package_id,path,data,sha256,sha1,pipeline_id,metadata)
         VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING id",
    )
    .bind(package)
    .bind(path)
    .bind(data)
    .bind(format!("{:x}", Sha256::digest(data)))
    .bind(legacy_sha1(data))
    .bind(access.pipeline_id)
    .bind(metadata)
    .fetch_one(&mut *access.tx)
    .await
    .map_err(internal)
}

const FILE: &str = "SELECT f.package_id,f.data,f.sha256,f.path,f.created_at,p.last_downloaded_at
    FROM generic_packages p JOIN generic_package_files f ON f.package_id=p.id
    WHERE p.project_id=$1 AND p.package_type=$2 AND p.status='default' AND f.pending_delete_at IS NULL";

pub(super) async fn download(
    mut access: auth::Grant,
    kind: &str,
    name: &str,
    version: Option<&str>,
    path: &str,
    method: &Method,
    headers: &HeaderMap,
) -> WebResult<Response> {
    let file: DownloadFile = sqlx::query_as(&format!("{FILE}
        AND p.name=$3 AND ($4::text IS NULL OR p.version=$4) AND f.path=$5 ORDER BY f.id DESC LIMIT 1"))
        .bind(access.project.id).bind(kind).bind(name).bind(version).bind(path)
        .fetch_optional(&mut *access.tx).await.map_err(internal)?.ok_or_else(missing)?;
    respond(access, file, method, headers, true).await
}

pub(super) async fn download_id(
    mut access: auth::Grant,
    kind: &str,
    file_id: i64,
    method: &Method,
    headers: &HeaderMap,
) -> WebResult<Response> {
    let file: DownloadFile = sqlx::query_as(&format!("{FILE} AND f.id=$3"))
        .bind(access.project.id)
        .bind(kind)
        .bind(file_id)
        .fetch_optional(&mut *access.tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    respond(access, file, method, headers, true).await
}
