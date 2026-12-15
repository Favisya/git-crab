use super::{App, WebError, WebResult, auth, bad_request, formats, internal, missing, protection};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};

pub(super) fn routes() -> Router<App> {
    Router::new().route(
        "/projects/{id}/packages/maven/{*resource}",
        get(download).put(upload),
    )
}

struct Address<'a> {
    name: &'a str,
    version: &'a str,
    file: &'a str,
    checksum: Option<&'a str>,
}

impl<'a> Address<'a> {
    fn parse(resource: &'a str) -> WebResult<Self> {
        let (path, filename) = resource.rsplit_once('/').ok_or_else(missing)?;
        // /authorize is an internal Workhorse handshake, never an artifact.
        if filename == "authorize" {
            return Err(missing());
        }
        let ordinary = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
        if filename.len() > 5000
            || matches!(filename, "" | "." | "..")
            || !filename.bytes().all(|b| ordinary(b) || b == b'+')
        {
            return Err(bad_request("file_name is invalid"));
        }
        // Only MD5 and SHA-1 are virtual files in CE. Gradle also publishes
        // SHA-256 and SHA-512 as ordinary downloadable package files.
        let (file, checksum) = match filename.rsplit_once('.') {
            Some((file, suffix @ ("md5" | "sha1"))) => (file, Some(suffix)),
            _ => (filename, None),
        };
        let metadata = matches!(
            file,
            "maven-metadata.xml" | "maven-metadata.xml.sha256" | "maven-metadata.xml.sha512"
        );
        let (name, version) = if metadata && !path.ends_with("-SNAPSHOT") {
            (path, "")
        } else {
            let (name, version) = path.rsplit_once('/').ok_or_else(|| {
                bad_request(
                    "400 Bad request - Validation failed: Name can't be blank, \
                     Maven metadatum app group can't be blank, Maven metadatum app group is invalid, \
                     Maven metadatum app name can't be blank, Maven metadatum app name is invalid, \
                     Name is invalid",
                )
            })?;
            if version.is_empty()
                || version.len() > 255
                || version == "."
                || version.contains("..")
                || !version.bytes().all(|b| ordinary(b) || b == b'+')
            {
                return Err(bad_request("Invalid Maven version"));
            }
            (name, version)
        };
        if !name.contains('/') {
            return Err(bad_request(
                "400 Bad request - Validation failed: Maven metadatum app group can't be blank, \
                 Maven metadatum app group is invalid",
            ));
        }
        if name.len() > 255
            || name
                .split('/')
                .any(|part| matches!(part, "" | "." | "..") || !part.bytes().all(ordinary))
            || matches!(file, "" | "." | "..")
        {
            return Err(bad_request("Invalid Maven coordinates"));
        }
        Ok(Self {
            name,
            version,
            file,
            checksum,
        })
    }

    async fn lookup(&self, access: &mut auth::Grant, upload: bool) -> WebResult<File> {
        // A republish appends another file. Select the ID and checksums from
        // one row, then serve that exact ID even if a newer upload commits.
        let file = sqlx::query_as(
            "SELECT f.id,f.sha1,coalesce(f.metadata->>'md5',md5(f.data)) AS md5
             FROM generic_packages p JOIN generic_package_files f ON f.package_id=p.id
             WHERE p.project_id=$1 AND p.package_type='maven' AND p.name=$2 AND p.version=$3
               AND p.status='default' AND f.pending_delete_at IS NULL AND f.path=$4
             ORDER BY f.id DESC LIMIT 1",
        )
        .bind(access.project.id)
        .bind(self.name)
        .bind(self.version)
        .bind(self.file)
        .fetch_optional(&mut *access.tx)
        .await
        .map_err(internal)?;
        if let Some(file) = file {
            return Ok(file);
        }
        let known_path: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM generic_packages WHERE project_id=$1 AND package_type='maven' AND name=$2 AND version=$3)",
        )
        .bind(access.project.id)
        .bind(self.name)
        .bind(self.version)
        .fetch_one(&mut *access.tx)
        .await
        .map_err(internal)?;
        Err(WebError(
            StatusCode::NOT_FOUND,
            match (upload, known_path) {
                (true, true) => "404 Not found",
                (false, false) => "404 Project Not Found",
                _ => "404 Package Not Found",
            },
        ))
    }
}

#[derive(sqlx::FromRow)]
struct File {
    id: i64,
    sha1: String,
    md5: String,
}

enum MavenError {
    Api(WebError),
    Checksum(WebError),
}

impl From<WebError> for MavenError {
    fn from(error: WebError) -> Self {
        Self::Api(error)
    }
}

impl IntoResponse for MavenError {
    fn into_response(self) -> Response {
        let checksum = matches!(self, Self::Checksum(_));
        let WebError(status, reason) = match self {
            Self::Api(error) | Self::Checksum(error) => error,
        };
        let message = match status {
            StatusCode::UNAUTHORIZED => "401 Unauthorized",
            StatusCode::FORBIDDEN => "403 Forbidden",
            StatusCode::NOT_FOUND if reason == "Not found" => "404 Not Found",
            _ => reason,
        };
        let body = match message {
            "file_name is invalid" => json!({"error":message}),
            "404 Not found" => json!({"message":message}),
            _ => json!({"message":message,"error":message}),
        };
        let mut response =
            (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response();
        if checksum {
            // CE sends a single JSON error object with the checksum media type.
            response
                .extensions_mut()
                .insert(super::super::FormattedError);
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        }
        if status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"GitLab Packages Registry\"".parse().unwrap(),
            );
        }
        response
    }
}

fn plain(text: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/plain"),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        text,
    )
        .into_response()
}

async fn download(
    State(app): State<App>,
    Path((id, resource)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, MavenError> {
    let mut access = formats::read(&app, &headers, &id).await?;
    let address = Address::parse(&resource)?;
    let file = address.lookup(&mut access, false).await?;
    if let Some(checksum) = address.checksum {
        access.tx.commit().await.map_err(internal)?;
        return Ok(plain(if checksum == "sha1" {
            file.sha1
        } else {
            file.md5
        }));
    }
    let mut response = formats::download_id(access, "maven", file.id, &method, &headers).await?;
    if matches!(
        response.status(),
        StatusCode::OK | StatusCode::PARTIAL_CONTENT
    ) {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            "application/octet-stream".parse().unwrap(),
        );
    }
    let headers = response.headers_mut();
    headers.remove("x-checksum-sha256");
    headers.insert("x-checksum-sha1", file.sha1.parse().map_err(internal)?);
    headers.insert("x-checksum-md5", file.md5.parse().map_err(internal)?);
    Ok(response)
}

async fn upload(
    State(app): State<App>,
    Path((id, resource)): Path<(String, String)>,
    headers: HeaderMap,
    request: Request,
) -> Result<Response, MavenError> {
    let (mut access, data) = formats::upload(&app, &headers, &id, request).await?;
    let address = Address::parse(&resource)?;
    if let Some(checksum) = address.checksum {
        protection::check_push(&app, &mut access, "maven", address.name).await?;
        // CE acknowledges MD5 without storing it. SHA-1 verifies the exact
        // ASCII digest, including the absence of a trailing newline.
        if checksum == "md5" {
            return Ok(plain(String::new()));
        }
        let file = address
            .lookup(&mut access, true)
            .await
            .map_err(MavenError::Checksum)?;
        if data.as_ref() != file.sha1.as_bytes() {
            return Err(MavenError::Checksum(WebError(
                StatusCode::CONFLICT,
                "409 Conflict",
            )));
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    formats::publish(
        &app,
        &mut access,
        formats::Artifact {
            kind: "maven",
            name: address.name,
            version: address.version,
            path: address.file,
            data: &data,
            metadata: &json!({"md5":format!("{:x}",md5::compute(&data))}),
            replace: true,
        },
    )
    .await?;
    access.tx.commit().await.map_err(internal)?;
    Ok(Json(Value::Null).into_response())
}
