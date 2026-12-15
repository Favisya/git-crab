mod auth;
mod catalog;
mod composer;
mod conan;
mod formats;
mod helm;
mod maven;
mod nuget;
mod pypi;
mod terraform;
pub(crate) use catalog::cleanup_worker;
pub(crate) use catalog::web_path;
pub(crate) mod import;
mod npm;
mod protection;
pub(crate) mod settings;

use super::bad_request;
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
};
use axum::{
    Extension, Json, Router,
    body::{Bytes, to_bytes},
    extract::{Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::ops::Range;

pub(crate) const LIMIT: usize = 16 * 1024 * 1024;

fn legacy_sha1(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, data)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn routes() -> Router<App> {
    let mut router = Router::new()
        .merge(protection::routes())
        .merge(composer::routes())
        .merge(conan::routes())
        .merge(helm::routes())
        .merge(maven::routes())
        .merge(nuget::routes())
        .merge(pypi::routes())
        .merge(terraform::routes())
        .route(
            "/projects/{id}/packages/generic/{name}/{version}/{*file}",
            get(download).put(upload),
        )
        .route(
            "/projects/{id}/packages/npm/{*resource}",
            get(npm::get)
                .put(npm::publish)
                .layer(Extension(npm::Scope::Project)),
        )
        .route(
            "/projects/{id}/packages/npm/-/package/{*resource}",
            get(npm::tags)
                .put(npm::set_tag)
                .delete(npm::delete_tag)
                .layer(Extension(npm::Scope::Project)),
        )
        .route(
            "/groups/{id}/-/packages/npm/{*resource}",
            get(npm::get).layer(Extension(npm::Scope::Group)),
        )
        .route(
            "/groups/{id}/-/packages/npm/-/package/{*resource}",
            get(npm::tags)
                .put(npm::set_tag)
                .delete(npm::delete_tag)
                .layer(Extension(npm::Scope::Group)),
        )
        .route(
            "/packages/npm/{*resource}",
            get(npm::get).layer(Extension(npm::Scope::Instance)),
        )
        .route(
            "/packages/npm/-/package/{*resource}",
            get(npm::tags)
                .put(npm::set_tag)
                .delete(npm::delete_tag)
                .layer(Extension(npm::Scope::Instance)),
        )
        .route("/projects/{id}/packages", get(catalog::list))
        .route("/groups/{id}/packages", get(catalog::group_list))
        .route(
            "/projects/{id}/packages/{package}",
            get(catalog::detail).delete(catalog::delete),
        )
        .route(
            "/projects/{id}/packages/{package}/package_files",
            get(catalog::files),
        )
        .route(
            "/projects/{id}/packages/{package}/package_files/{file}",
            delete(catalog::delete_file),
        )
        .route(
            "/projects/{id}/packages/{package}/package_files/{file}/download",
            get(download_id),
        );
    for (prefix, scope) in [
        ("/projects/{id}/packages/npm", npm::Scope::Project),
        ("/groups/{id}/-/packages/npm", npm::Scope::Group),
        ("/packages/npm", npm::Scope::Instance),
    ] {
        for path in ["advisories/bulk", "audits/quick"] {
            router = router.route(
                &format!("{prefix}/-/npm/v1/security/{path}"),
                post(npm::audit).layer(Extension(scope)),
            );
        }
    }
    router
}

#[derive(Deserialize)]
struct Address {
    id: String,
    name: String,
    version: String,
    file: String,
}
impl Address {
    fn validate(&self) -> WebResult<()> {
        fn ordinary(c: u8) -> bool {
            c.is_ascii_alphanumeric() || b"._-+".contains(&c)
        }
        fn segment(s: &str) -> bool {
            !s.is_empty()
                && s.len() <= 255
                && !matches!(s, "." | "..")
                && !s.starts_with(['~', '@'])
                && !s.ends_with(['~', '@'])
                && s.bytes().all(|b| ordinary(b) || matches!(b, b'~' | b'@'))
        }
        if self.name.is_empty()
            || self.name.len() > 255
            || matches!(self.name.as_str(), "." | "..")
            || !self.name.bytes().all(ordinary)
            || self.version.is_empty()
            || self.version.len() > 255
            || self.version == "."
            || self.version.contains("..")
            || !self.version.bytes().all(ordinary)
            || self.file.len() > 1024
            || !self.file.split('/').all(segment)
        {
            return Err(bad_request(
                "Invalid generic package name, version or file name",
            ));
        }
        Ok(())
    }
}

fn stored_name(path: &str) -> String {
    if !path.contains('/') {
        return path.to_owned();
    }
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(out, "%{byte:02X}").expect("writing to a string");
        }
    }
    out
}

#[derive(Deserialize, Default)]
struct Upload {
    status: Option<String>,
    select: Option<String>,
}

#[derive(sqlx::FromRow)]
struct FileRow {
    id: i64,
    package_id: i64,
    path: String,
    created_at: DateTime<Utc>,
    size: i32,
    pipeline_id: Option<i64>,
    sha256: String,
    sha1: Option<String>,
    #[sqlx(default)]
    md5: Option<String>,
}
impl FileRow {
    fn json(&self) -> Value {
        json!({"id":self.id,"package_id":self.package_id,"created_at":self.created_at,
            "file_name":stored_name(&self.path),"size":self.size,"file_md5":self.md5,"file_sha1":self.sha1,"file_sha256":self.sha256})
    }
}

async fn upload(
    State(app): State<App>,
    Path(address): Path<Address>,
    Query(options): Query<Upload>,
    headers: HeaderMap,
    request: Request,
) -> WebResult<Response> {
    address.validate()?;
    let select = match options.select.as_deref() {
        None => false,
        Some("package_file") => true,
        _ => return Err(bad_request("Invalid package response format")),
    };
    if options
        .status
        .as_deref()
        .is_some_and(|s| !matches!(s, "default" | "hidden"))
    {
        return Err(bad_request("Invalid package status"));
    }
    let preliminary = auth::named_upload(&app, &headers, &address.id).await?;
    let original = preliminary.project.id;
    preliminary.tx.commit().await.map_err(internal)?;
    // A slow upload cannot retain database locks or an obsolete authorization.
    let data = to_bytes(request.into_body(), LIMIT).await.map_err(|_| {
        WebError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Generic package file exceeds the upload limit",
        )
    })?;
    let sha = format!("{:x}", Sha256::digest(&data));
    let mut access = auth::named_upload(&app, &headers, &address.id).await?;
    if access.project.id != original {
        return Err(missing());
    }
    protection::check_push(&app, &mut access, "generic", &address.name).await?;
    let (package,status):(i64,String)=sqlx::query_as(
        "INSERT INTO generic_packages(project_id,name,version,creator,status,latest_pipeline_id) VALUES($1,$2,$3,$4,coalesce($5,'default'),$6)
         ON CONFLICT(project_id,package_type,name,version) WHERE status <> 'pending_destruction'
         DO UPDATE SET latest_pipeline_id=coalesce(EXCLUDED.latest_pipeline_id,generic_packages.latest_pipeline_id) RETURNING id,status")
        .bind(original).bind(&address.name).bind(&address.version).bind((!access.actor.is_empty()).then_some(&access.actor)).bind(options.status.as_deref()).bind(access.pipeline_id)
        .fetch_one(&mut *access.tx).await.map_err(internal)?;
    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM generic_package_files
            WHERE package_id=$1 AND path=$2 AND pending_delete_at IS NULL)",
    )
    .bind(package)
    .bind(&address.file)
    .fetch_one(&mut *access.tx)
    .await
    .map_err(internal)?;
    if duplicate
        && !settings::generic_duplicates_allowed(
            &mut access.tx,
            original,
            &address.name,
            &address.version,
        )
        .await?
    {
        return Err(bad_request(
            "400 Bad request - Duplicate package is not allowed",
        ));
    }
    if let Some(requested) = options
        .status
        .as_deref()
        .filter(|requested| *requested != status)
    {
        if !access.role.is_some_and(|role| role >= Permission::Maintain) {
            return Err(WebError(
                StatusCode::FORBIDDEN,
                "403 Forbidden - Insufficient permissions to change the package status",
            ));
        }
        sqlx::query("UPDATE generic_packages SET status=$2 WHERE id=$1")
            .bind(package)
            .bind(requested)
            .execute(&mut *access.tx)
            .await
            .map_err(internal)?;
    }
    let file: FileRow = sqlx::query_as(
        "INSERT INTO generic_package_files(package_id,path,data,sha256,pipeline_id) VALUES($1,$2,$3,$4,$5)
         RETURNING id,package_id,path,pipeline_id,created_at,octet_length(data) AS size,sha256,sha1",
    )
    .bind(package)
    .bind(&address.file)
    .bind(data.as_ref())
    .bind(sha)
    .bind(access.pipeline_id)
    .fetch_one(&mut *access.tx)
    .await
    .map_err(internal)?;
    access.tx.commit().await.map_err(internal)?;
    if select {
        let mut entity = file.json();
        entity.as_object_mut().unwrap().extend(
            json!({"updated_at":file.created_at,"file_store":1,"status":"default",
                "file":{"url":format!("/api/v4/projects/{}/packages/{package}/package_files/{}/download",access.project.api_id,file.id)},
                "project_id":access.project.api_id,"file_final_path":null,"new_file_path":null,
                "verification_state":0,"verification_retry_at":null,"verified_at":null,
                "verification_failure":null,"verification_retry_count":null,
                "verification_checksum":null,"verification_started_at":null})
                .as_object().cloned().unwrap(),
        );
        Ok(Json(entity).into_response())
    } else {
        Ok((StatusCode::CREATED, Json(json!({"message":"201 Created"}))).into_response())
    }
}

#[derive(Deserialize)]
struct DownloadOptions {
    download_mode: Option<String>,
}

impl DownloadOptions {
    fn error(&self) -> Option<Response> {
        self.download_mode
            .as_deref()
            .is_some_and(|mode| !matches!(mode, "proxy" | "direct"))
            .then(|| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"download_mode does not have a valid value"})),
                )
                    .into_response()
            })
    }
}

#[derive(sqlx::FromRow)]
struct DownloadFile {
    package_id: i64,
    data: Vec<u8>,
    sha256: String,
    path: String,
    created_at: DateTime<Utc>,
    last_downloaded_at: Option<DateTime<Utc>>,
}

async fn download(
    State(app): State<App>,
    Path(address): Path<Address>,
    Query(options): Query<DownloadOptions>,
    method: Method,
    headers: HeaderMap,
) -> WebResult<Response> {
    if let Some(error) = options.error() {
        return Ok(error);
    }
    address.validate()?;
    let mut access = auth::named_download(&app, &headers, &address.id).await?;
    let file: DownloadFile=sqlx::query_as(
        "SELECT f.package_id,f.data,f.sha256,f.path,f.created_at,p.last_downloaded_at FROM generic_packages p JOIN generic_package_files f ON f.package_id=p.id
         WHERE p.project_id=$1 AND p.package_type='generic' AND p.name=$2 AND p.version=$3 AND f.path=$4
           AND p.status IN ('default','hidden','deprecated') AND f.pending_delete_at IS NULL
         ORDER BY f.id DESC LIMIT 1")
        .bind(access.project.id).bind(&address.name).bind(&address.version).bind(&address.file)
        .fetch_optional(&mut *access.tx).await.map_err(internal)?.ok_or_else(missing)?;
    respond(access, file, &method, &headers, true).await
}

async fn download_id(
    State(app): State<App>,
    Path((project, id, file)): Path<(String, i64, i64)>,
    Query(options): Query<DownloadOptions>,
    method: Method,
    headers: HeaderMap,
) -> WebResult<Response> {
    if let Some(error) = options.error() {
        return Ok(error);
    }
    let mut access = auth::grant(&app, &headers, &project, Permission::Read).await?;
    let file: DownloadFile=sqlx::query_as(
        "SELECT f.package_id,f.data,f.sha256,f.path,f.created_at,p.last_downloaded_at FROM generic_packages p JOIN generic_package_files f ON p.id=f.package_id
         WHERE p.project_id=$1 AND p.id=$2 AND f.id=$3
           AND p.status IN ('default','error','deprecated') AND f.pending_delete_at IS NULL")
        .bind(access.project.id).bind(id).bind(file).fetch_optional(&mut *access.tx).await.map_err(internal)?.ok_or_else(missing)?;
    respond(access, file, &method, &headers, false).await
}

async fn respond(
    mut access: auth::Grant,
    file: DownloadFile,
    method: &Method,
    headers: &HeaderMap,
    named: bool,
) -> WebResult<Response> {
    if method != Method::HEAD
        && file
            .last_downloaded_at
            .is_none_or(|date| date < Utc::now() - chrono::TimeDelta::minutes(1))
    {
        sqlx::query("UPDATE generic_packages SET last_downloaded_at=clock_timestamp()
            WHERE id=(SELECT id FROM generic_packages WHERE id=$1 AND
                (last_downloaded_at IS NULL OR last_downloaded_at<clock_timestamp()-interval '1 minute')
                FOR NO KEY UPDATE SKIP LOCKED)")
        .bind(file.package_id)
        .execute(&mut *access.tx)
        .await
        .map_err(internal)?;
    }
    access.tx.commit().await.map_err(internal)?;
    let name = stored_name(&file.path).replace('%', "%25");
    let disposition = format!("attachment; filename=\"{name}\"; filename*=UTF-8''{name}");
    let modified = file
        .created_at
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string();
    let mut response = Response::builder()
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::LAST_MODIFIED, &modified)
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if named {
        response = response.header("x-checksum-sha256", &file.sha256);
    }
    let not_modified = headers.get(header::IF_NONE_MATCH).map_or_else(
        || {
            headers
                .get(header::IF_MODIFIED_SINCE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| DateTime::parse_from_rfc2822(value).ok())
                .is_some_and(|date| date.timestamp() >= file.created_at.timestamp())
        },
        |value| value == "*",
    );
    if not_modified {
        return response
            .status(StatusCode::NOT_MODIFIED)
            .body(axum::body::Body::empty())
            .map_err(internal);
    }
    let data = Bytes::from(file.data);
    let size = data.len();
    let range = headers.get(header::RANGE).filter(|_| {
        headers
            .get(header::IF_RANGE)
            .is_none_or(|value| value.as_bytes() == modified.as_bytes())
    });
    let media = if named {
        named_media_type(&file.path)
    } else {
        "application/octet-stream"
    };
    let selected = range.map_or(Ok(None), |header| {
        byte_range(header.to_str().map_err(|_| RangeError::Malformed)?, size)
    });
    let body = match selected {
        Ok(Some(range)) => {
            response = response.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {}-{}/{size}", range.start, range.end - 1),
            );
            data.slice(range)
        }
        Ok(None) => data,
        Err(error) => {
            if matches!(error, RangeError::OutsideFile) {
                response = response.header(header::CONTENT_RANGE, format!("bytes */{size}"));
            }
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(
                    "{\"message\":\"Invalid byte range\"}",
                ))
                .map_err(internal);
        }
    };
    response
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, media)
        .header(header::CONTENT_LENGTH, body.len())
        .body(axum::body::Body::from(body))
        .map_err(internal)
}

fn named_media_type(path: &str) -> &'static str {
    match mime_guess::from_path(path).first_raw() {
        Some(
            media @ ("application/gzip"
            | "application/zip"
            | "application/x-7z-compressed"
            | "application/x-xz"
            | "application/x-debian-package"
            | "application/java-archive"
            | "application/vnd.android.package-archive"
            | "application/x-apple-diskimage"
            | "application/x-tar"
            | "application/x-gtar"
            | "application/x-bzip2"
            | "application/x-iso9660-image"),
        ) => media,
        _ => "application/octet-stream",
    }
}

enum RangeError {
    Malformed,
    OutsideFile,
}

fn byte_range(value: &str, size: usize) -> Result<Option<Range<usize>>, RangeError> {
    let mut selected = None;
    let mut multiple = false;
    let mut non_overlapping = false;
    for spec in value
        .strip_prefix("bytes=")
        .ok_or(RangeError::Malformed)?
        .split(',')
        .map(str::trim)
        .filter(|spec| !spec.is_empty())
    {
        let (start, end) = spec.split_once('-').ok_or(RangeError::Malformed)?;
        let (start, end) = (start.trim(), end.trim());
        let number = |value: &str| value.parse::<usize>().map_err(|_| RangeError::Malformed);
        let (start, end) = if start.is_empty() {
            (size.saturating_sub(number(end)?), size)
        } else {
            let start = number(start)?;
            if start >= size {
                non_overlapping = true;
                continue;
            }
            let end = if end.is_empty() {
                size
            } else {
                number(end)?.saturating_add(1).min(size)
            };
            if start >= end {
                return Err(RangeError::Malformed);
            }
            (start, end)
        };
        if start < end {
            multiple |= selected.replace(start..end).is_some();
        } else {
            non_overlapping = true;
        }
    }
    if selected.is_none() && non_overlapping && size != 0 {
        return Err(RangeError::OutsideFile);
    }
    Ok(if multiple { None } else { selected })
}
