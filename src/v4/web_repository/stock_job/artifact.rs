use super::{Job, redirect, session, stock_shell};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
    sessions,
    v4::{ci_visibility::QueryCredentials, coordinator::artifacts},
    web::escape,
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, SecondsFormat, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::fmt::Write as _;

const ASSETS: &str = r#"<link rel="stylesheet" href="/assets/page_bundles/ci_status-a006c60710290cfcd08d0078175fd4a707bd5222916575db6bd236cbd8a8bbe8.css">"#;
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Clone, Copy)]
pub(crate) enum Read<'a> {
    Download,
    Browse(&'a str),
    File(&'a str),
    Raw(&'a str),
}

impl<'a> Read<'a> {
    pub(super) fn parse(suffix: &'a str) -> Option<Self> {
        let path = suffix.strip_prefix("/artifacts/")?;
        match path {
            "download" => Some(Self::Download),
            "browse" | "browse/" => Some(Self::Browse("")),
            _ if path.starts_with("browse/") => {
                valid_path(path.strip_prefix("browse/")?.trim_end_matches('/')).map(Self::Browse)
            }
            _ if path.starts_with("file/") => {
                valid_path(path.strip_prefix("file/")?).map(Self::File)
            }
            _ if path.starts_with("raw/") => valid_path(path.strip_prefix("raw/")?).map(Self::Raw),
            _ => None,
        }
    }
}

fn valid_path(path: &str) -> Option<&str> {
    (!path.contains('\\')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | "..")))
    .then_some(path)
}

fn private(error: WebError) -> WebError {
    if matches!(error.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        missing()
    } else {
        error
    }
}

pub(super) async fn sidebar(app: &App, headers: &HeaderMap, job: &Job) -> WebResult<Option<Value>> {
    let (mut tx, project) = match artifacts::archive_reader(
        app,
        &job.project_path,
        headers,
        &QueryCredentials::default(),
        false,
    )
    .await
    {
        Ok(reader) => reader,
        Err(error)
            if matches!(
                error.0,
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let level = artifacts::archive_access(&project)?;
    let id = job.entity["id"].as_i64().ok_or_else(missing)?;
    let row: Option<(bool, bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT a.job_id IS NOT NULL, NOT forge_ci_artifacts_released(p.id), a.expires_at
         FROM ci_jobs j JOIN ci_pipelines p ON p.id=j.pipeline_id
         LEFT JOIN ci_job_artifacts a ON a.job_id=j.id AND a.file_type='archive'
         WHERE j.id=$1 AND p.project_id=$2 AND j.artifact_access<=$3",
    )
    .bind(id)
    .bind(project.id)
    .bind(level)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    Ok(row.map(|(archive, locked, expiry)| {
        let mut detail = json!({"locked":locked});
        if archive {
            let path = format!("{}/artifacts", job.path);
            let expired = expiry.is_some_and(|time| time <= Utc::now());
            let available = !expired || locked;
            if available {
                detail["download_path"] = format!("{path}/download").into();
                detail["browse_path"] = format!("{path}/browse").into();
            }
            if let Some(time) = expiry {
                detail["expire_at"] = time.to_rfc3339_opts(SecondsFormat::Millis, true).into();
                detail["expired"] = expired.into();
                if available && job.repo.permission >= Permission::Write && !job.state.archived {
                    detail["keep_path"] = format!("{path}/keep").into();
                }
            }
        }
        detail
    }))
}

pub(super) async fn read(
    app: &App,
    headers: &HeaderMap,
    project: &str,
    id: i64,
    action: Read<'_>,
    uri: &Uri,
) -> WebResult<Response> {
    let mut result = match action {
        Read::Download => {
            let file_type = uri.query().and_then(|query| {
                url::form_urlencoded::parse(query.as_bytes())
                    .find(|(key, _)| key == "file_type")
                    .map(|(_, value)| value.into_owned())
            });
            if file_type.as_deref() == Some("trace") {
                let (trace, _) =
                    crate::v4::coordinator::trace::visible_trace(app, headers, project, id, None)
                        .await?;
                (
                    [
                        (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
                        (header::CONTENT_DISPOSITION, "attachment; filename=job.log"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    trace,
                )
                    .into_response()
            } else {
                artifacts::native_download(app, project, id, headers, file_type)
                    .await
                    .map_err(private)?
            }
        }
        Read::Raw(path) => artifacts::native_entry(app, project, id, path, headers)
            .await
            .map_err(private)?,
        Read::Browse(path) | Read::File(path) => {
            let job = Job::load(app, headers, project, id)
                .await
                .map_err(private)?;
            page(app, headers, &job, id, action, path).await?
        }
    };
    result.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    Ok(result)
}

fn entry_path(job: &Job, action: &str, path: &str) -> String {
    let suffix = path
        .split('/')
        .map(|part| utf8_percent_encode(part, PATH_SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/");
    format!("{}/artifacts/{action}/{suffix}", job.path)
}

fn human_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn icon(name: &str) -> String {
    format!(
        r#"<svg class="gl-icon s16" aria-hidden="true"><use href="{}#{name}"></use></svg>"#,
        stock_shell::SPRITE_ICONS,
    )
}

fn header(job: &Job, id: i64) -> String {
    let pipeline = &job.entity["pipeline"];
    let commit = job.entity["commit"]["short_id"]
        .as_str()
        .unwrap_or_default();
    let reference = pipeline["ref"].as_str().unwrap_or_default();
    let status = super::detailed_status(job.status(), &job.path);
    let status_icon = status["icon"].as_str().map(icon).unwrap_or_default();
    let status_text = status["text"].as_str().unwrap_or_default();
    format!(
        r#"<div class="content-block build-header top-area page-content-header">
<div class="header-content">{status_icon} <span>{status_text}</span>
<strong>Job <a class="js-build-id" href="{job_path}">#{id}</a></strong> in pipeline
<strong><a href="{pipeline_path}">#{pipeline_id}</a></strong> for
<strong>{commit}</strong> from <strong>{reference}</strong></div></div>"#,
        status_text = escape(status_text),
        job_path = escape(&job.path),
        pipeline_path = escape(&job.pipeline_path),
        pipeline_id = pipeline["id"],
        commit = escape(commit),
        reference = escape(reference),
    )
}

fn breadcrumbs(job: &Job, path: &str, file: bool) -> String {
    let root = format!("{}/artifacts/browse", job.path);
    let mut nav = format!(
        r#"<ul class="breadcrumb repo-breadcrumb"><li class="breadcrumb-item"><a href="{}">Artifacts</a></li>"#,
        escape(&root),
    );
    let mut current = String::new();
    for segment in path.split('/').filter(|segment| !segment.is_empty()) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(segment);
        let last = file && current == path;
        let target = entry_path(job, if last { "file" } else { "browse" }, &current);
        write!(
            nav,
            r#"<li class="breadcrumb-item"><a href="{}">{}</a></li>"#,
            escape(&target),
            escape(segment),
        )
        .expect("writing to a String succeeds");
    }
    nav.push_str("</ul>");
    nav
}

async fn page(
    app: &App,
    headers: &HeaderMap,
    job: &Job,
    id: i64,
    action: Read<'_>,
    path: &str,
) -> WebResult<Response> {
    let file = matches!(action, Read::File(_));
    let directory = if file {
        path.rsplit_once('/').map_or("", |(parent, _)| parent)
    } else {
        path
    };
    let entries = artifacts::tree::children(app, &job.project_path, id, headers, directory)
        .await
        .map_err(private)?;
    let mut body = header(job, id);
    body.push_str(r#"<div class="tree-holder"><div class="nav-block">"#);
    body.push_str(&breadcrumbs(job, path, file));
    if file {
        let entry = entries
            .iter()
            .find(|entry| entry.path == path && entry.kind == "file")
            .ok_or_else(missing)?;
        let raw = escape(&entry_path(job, "raw", path));
        let name = escape(&entry.name);
        let size = entry.size.map(human_bytes).unwrap_or_default();
        write!(
            body,
            r#"</div><article class="file-holder">
<div class="js-file-title file-title-flex-parent gl-justify-between gl-gap-3 gl-px-4 gl-py-3">
<div>{} <strong>{name}</strong> <span>{size}</span></div>
<div class="file-actions"><a class="gl-button btn btn-default" href="{raw}?inline=false" download="{name}">{} Download</a></div>
</div><div class="gl-p-5">The source could not be displayed because it is stored as a job artifact.
You can <a href="{raw}">download it</a> instead.</div></article>"#,
            icon("doc-text"),
            icon("download"),
        )
        .expect("writing to a String succeeds");
    } else {
        let download = format!("{}/artifacts/download", job.path);
        write!(
            body,
            r#"<div class="tree-controls"><a href="{}" rel="nofollow" download="" class="download gl-button btn btn-default">{} Download artifacts archive</a></div></div>
<div class="tree-content-holder"><table class="table tree-table">
<thead><tr><th>Name</th><th>Size</th><th class="gl-w-8" aria-label="Actions"></th></tr></thead><tbody>"#,
            escape(&download),
            icon("download"),
        )
        .expect("writing to a String succeeds");
        if !directory.is_empty() {
            let parent = directory.rsplit_once('/').map_or("", |(parent, _)| parent);
            let target = escape(&entry_path(job, "browse", parent));
            write!(body, r#"<tr class="tree-item"><td class="tree-item-file-name">{} <a href="{target}">..</a></td><td></td><td></td></tr>"#, icon("folder"))
                .expect("writing to a String succeeds");
        }
        for entry in entries {
            let path = entry.path.trim_end_matches('/');
            let Some(path) = valid_path(path) else {
                continue;
            };
            let name = escape(&entry.name);
            if entry.kind == "directory" {
                let target = escape(&entry_path(job, "browse", &entry.path));
                write!(body, r#"<tr class="tree-item" data-link="{target}"><td class="tree-item-file-name">{} <a href="{target}" class="str-truncated" data-testid="directory-name-link"><span>{name}</span></a></td><td></td><td></td></tr>"#, icon("folder"))
                    .expect("writing to a String succeeds");
            } else {
                let target = escape(&entry_path(job, "file", path));
                let raw = escape(&entry_path(job, "raw", path));
                let size = entry.size.map(human_bytes).unwrap_or_default();
                write!(body, r#"<tr class="tree-item js-artifact-tree-row" data-link="{target}" data-external-link="false"><td class="tree-item-file-name">{} <a href="{target}" class="str-truncated"><span>{name}</span></a></td><td>{size}</td><td><a href="{raw}?inline=false" title="Download" aria-label="Download" target="_blank" rel="noopener" download="{name}">{}</a></td></tr>"#, icon("doc-text"), icon("download"))
                    .expect("writing to a String succeeds");
            }
        }
        body.push_str("</tbody></table></div>");
    }
    body.push_str("</div>");

    let page_id = if file {
        "projects:artifacts:file"
    } else {
        "projects:artifacts:browse"
    };
    let title = format!(
        "{}Artifacts · {} (#{id}) · Jobs",
        if path.is_empty() {
            String::new()
        } else {
            format!("{path} · ")
        },
        job.entity["name"].as_str().unwrap_or_default(),
    );
    stock_shell::render(
        app,
        &job.project,
        &job.repo.actor,
        stock_shell::Page {
            lang: sessions::page_locale(headers),
            active: "build/jobs",
            body: &body,
            assets: ASSETS,
            id: page_id,
            type_id: "",
            title: &title,
            reference: None,
            globals: None,
        },
    )
    .await
}

pub(super) async fn keep(
    State(app): State<App>,
    Path((owner, project, id)): Path<(String, String, i64)>,
    headers: HeaderMap,
) -> WebResult<Response> {
    session(&app, &headers).await?;
    let route = format!("{owner}/{project}");
    let job = Job::load(&app, &headers, &route, id).await?;
    artifacts::keep_archive(&app, &route, id, &headers).await?;
    redirect(&job.path)
}
