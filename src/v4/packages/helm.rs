//! Project Helm repositories. A single chart version may exist in several channels.
use super::{LIMIT, bad_request, formats};
use crate::{
    App,
    access::{WebError, WebResult, internal},
};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::read::GzDecoder;
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Read, sync::LazyLock};

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/projects/{id}/packages/helm/api/{channel}/charts",
            post(upload),
        )
        .route(
            "/projects/{id}/packages/helm/{channel}/index.yaml",
            get(index),
        )
        .route(
            "/projects/{id}/packages/helm/{channel}/charts/{file}",
            get(download),
        )
        .layer(axum::middleware::map_response(formats::challenge))
}

fn basic_only(headers: &HeaderMap) -> WebResult<()> {
    // Public registries can be read anonymously. Explicit credentials must
    // arrive through Basic auth, including deploy tokens and CI job tokens.
    if ["job-token", "private-token", "deploy-token"]
        .iter()
        .any(|key| headers.contains_key(*key))
        || headers.get_all(header::AUTHORIZATION).iter().any(|auth| {
            !auth
                .to_str()
                .ok()
                .and_then(|v| v.split_once(' '))
                .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("Basic"))
        })
    {
        return Err(WebError(StatusCode::UNAUTHORIZED, "401 Unauthorized"));
    }
    Ok(())
}

fn validate_name(value: &str) -> WebResult<()> {
    static VALID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9]+(?:[._-][A-Za-z0-9]+)*$").unwrap());
    if value.len() > 255 || !VALID.is_match(value) {
        return Err(bad_request("Invalid Helm chart name or channel"));
    }
    Ok(())
}

fn chart_metadata(data: &[u8]) -> WebResult<Value> {
    // Read metadata only. Do not unpack paths or follow links, and bound both
    // the decompressed bytes scanned and the size of the Chart.yaml document.
    let mut archive = tar::Archive::new(GzDecoder::new(data).take(LIMIT as u64));
    let invalid = |_| bad_request("Invalid Helm archive");
    for entry in archive.entries().map_err(invalid)?.raw(true) {
        let mut entry = entry.map_err(invalid)?;
        if !entry.header().entry_type().is_file() || !entry.path_bytes().ends_with(b"/Chart.yaml") {
            continue;
        }
        if entry.size() > 1024 * 1024 {
            return Err(bad_request("Chart.yaml too big"));
        }
        let mut doc = String::new();
        entry.read_to_string(&mut doc).map_err(invalid)?;
        // CE loads Chart.yaml with aliases disabled. Avoid expanding repeated
        // anchor references into unbounded JSON before storing the metadata.
        static ALIAS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:^|[\s\[\{,])\*[^\s\[\]{},]+").unwrap());
        if ALIAS.is_match(&doc) {
            return Err(bad_request("Chart.yaml aliases are not supported"));
        }
        return yaml_serde::from_str(&doc).map_err(|_| bad_request("Invalid Chart.yaml"));
    }
    Err(bad_request("Chart.yaml not found within a directory"))
}

async fn upload(
    State(app): State<App>,
    Path((id, channel)): Path<(String, String)>,
    headers: HeaderMap,
    request: Request,
) -> WebResult<Response> {
    validate_name(&channel)?;
    basic_only(&headers)?;
    let (mut access, data) = formats::upload(&app, &headers, &id, request).await?;
    let mut form = formats::multipart(&headers, data).await?;
    let invalid = |_| bad_request("Invalid Helm upload");
    let mut content = None;
    while let Some(field) = form.next_field().await.map_err(invalid)? {
        if field.name() == Some("chart") {
            if field.file_name().is_none() || content.is_some() {
                return Err(bad_request("Expected one Helm chart file"));
            }
            content = Some(field.bytes().await.map_err(invalid)?);
        }
    }
    let Some(data) = content else {
        return Ok(crate::v4::parameter_error("chart is missing").into_response());
    };
    let metadata = json!({"channel":channel, "chart":chart_metadata(&data)?});
    let chart = &metadata["chart"];
    if chart.get("appVersion").is_some_and(|v| !v.is_string()) {
        return Err(bad_request("Chart appVersion must be a string"));
    }
    let name = chart["name"]
        .as_str()
        .ok_or_else(|| bad_request("Chart name is missing"))?;
    validate_name(name)?;
    let version = chart["version"]
        .as_str()
        .ok_or_else(|| bad_request("Chart version is missing"))?;
    if version.len() > 255
        || semver::Version::parse(version.strip_prefix('v').unwrap_or(version)).is_err()
    {
        return Err(bad_request("Invalid Helm version"));
    }
    let path = format!("{name}-{version}.tgz");
    formats::publish(
        &app,
        &mut access,
        formats::Artifact {
            kind: "helm",
            name,
            version,
            path: &path,
            data: &data,
            metadata: &metadata,
            replace: true,
        },
    )
    .await?;
    access.tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(json!({"message":"201 Created"}))).into_response())
}

#[derive(sqlx::FromRow)]
struct Chart {
    name: String,
    path: String,
    sha256: String,
    created_at: DateTime<Utc>,
    chart: Value,
}

async fn index(
    State(app): State<App>,
    Path((id, channel)): Path<(String, String)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    validate_name(&channel)?;
    basic_only(&headers)?;
    let mut access = formats::read(&app, &headers, &id).await?;
    // Filter by channel before choosing the newest upload of each version.
    let rows: Vec<Chart> = sqlx::query_as(
        "SELECT DISTINCT ON (p.id) p.name,f.path,f.sha256,f.created_at,f.metadata->'chart' AS chart
         FROM generic_packages p JOIN generic_package_files f ON f.package_id=p.id
         WHERE p.project_id=$1 AND p.package_type='helm' AND p.status='default'
           AND f.pending_delete_at IS NULL AND f.metadata->>'channel'=$2
         ORDER BY p.id,f.id DESC",
    )
    .bind(access.project.id)
    .bind(&channel)
    .fetch_all(&mut *access.tx)
    .await
    .map_err(internal)?;
    let mut entries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for row in rows {
        let mut entry = row.chart;
        entry["created"] = json!(row.created_at.to_rfc3339_opts(SecondsFormat::Nanos, true));
        entry["digest"] = json!(row.sha256);
        entry["urls"] = json!([format!("charts/{}", row.path)]);
        entries.entry(row.name).or_default().push(entry);
    }
    let context = format!("/api/v4/projects/{}/packages/helm", id.replace('/', "%2F"));
    let index = json!({"apiVersion":"v1","entries":entries,
        "generated":Utc::now().to_rfc3339_opts(SecondsFormat::Nanos,true),
        "serverInfo":{"contextPath":context}});
    let yaml = yaml_serde::to_string(&index).map_err(internal)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/yaml"),
            (header::CACHE_CONTROL, "max-age=0, private, must-revalidate"),
        ],
        yaml,
    )
        .into_response())
}

async fn download(
    State(app): State<App>,
    Path((id, channel, file)): Path<(String, String, String)>,
    method: Method,
    headers: HeaderMap,
) -> WebResult<Response> {
    validate_name(&channel)?;
    basic_only(&headers)?;
    let mut access = formats::read(&app, &headers, &id).await?;
    let file_id = sqlx::query_scalar(
        "SELECT f.id FROM generic_packages p JOIN generic_package_files f ON f.package_id=p.id
         WHERE p.project_id=$1 AND p.package_type='helm' AND p.status='default'
           AND f.pending_delete_at IS NULL AND f.metadata->>'channel'=$2 AND f.path=$3
         ORDER BY f.id DESC LIMIT 1",
    )
    .bind(access.project.id)
    .bind(channel)
    .bind(file)
    .fetch_optional(&mut *access.tx)
    .await
    .map_err(internal)?
    .ok_or(WebError(StatusCode::NOT_FOUND, "404 Not found"))?;
    formats::download_id(access, "helm", file_id, &method, &headers).await
}
