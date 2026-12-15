use super::{App, Cursor, HeaderMap, Path, Query, Response, State, WebResult};
use super::{QueryCredentials, available_archive, bad_request, internal, missing};
use crate::v4::{Pagination, boolean};
use axum::{
    extract::OriginalUri,
    http::{HeaderValue, header},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct Filter {
    #[serde(default)]
    path: String,
    #[serde(default, deserialize_with = "boolean")]
    recursive: bool,
    #[serde(flatten)]
    paging: Pagination,
    #[serde(flatten)]
    credentials: QueryCredentials,
}

#[derive(Serialize)]
pub(in crate::v4) struct Entry {
    pub(in crate::v4) name: String,
    pub(in crate::v4) path: String,
    #[serde(rename = "type")]
    pub(in crate::v4) kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::v4) size: Option<u64>,
    mode: Option<String>,
}

pub(super) async fn list(
    State(app): State<App>,
    Path((project, job)): Path<(String, i64)>,
    Query(filter): Query<Filter>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> WebResult<Response> {
    let paging = filter.paging.validate()?;
    let rows = entries(
        &app,
        &project,
        job,
        &headers,
        &filter.credentials,
        filter.path,
        filter.recursive,
    )
    .await?;
    let total = rows.len() as u64;
    let mut response = paging.response(&app.origin, &uri, paging.slice(rows), total)?;
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

pub(in crate::v4) async fn children(
    app: &App,
    project: &str,
    job: i64,
    headers: &HeaderMap,
    directory: &str,
) -> WebResult<Vec<Entry>> {
    entries(
        app,
        project,
        job,
        headers,
        &QueryCredentials::default(),
        directory.into(),
        false,
    )
    .await
}

async fn entries(
    app: &App,
    project: &str,
    job: i64,
    headers: &HeaderMap,
    credentials: &QueryCredentials,
    directory: String,
    recursive: bool,
) -> WebResult<Vec<Entry>> {
    let (_, archive, permit) = available_archive(app, project, job, headers, credentials).await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        read_tree(archive, &directory, recursive)
    })
    .await
    .map_err(internal)?
}

fn read_tree(archive: Vec<u8>, path: &str, recursive: bool) -> WebResult<Vec<Entry>> {
    let path = path
        .strip_prefix("./")
        .unwrap_or(path)
        .trim_end_matches('/');
    let prefix = if path.is_empty() {
        String::new()
    } else {
        format!("{path}/")
    };
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))
        .map_err(|_| bad_request("Invalid artifact ZIP"))?;
    let mut found = prefix.is_empty();
    let mut rows = BTreeMap::new();
    for index in 0..zip.len() {
        let file = zip
            .by_index_raw(index)
            .map_err(|_| bad_request("Invalid artifact ZIP"))?;
        let Ok(name) = file.name() else {
            continue;
        };
        let Some(relative) = name.strip_prefix(&prefix) else {
            continue;
        };
        if file.is_symlink() || file.enclosed_name().is_none() || name.chars().any(char::is_control)
        {
            continue;
        }
        found = true;
        let relative = relative.trim_end_matches('/');
        if relative.is_empty() {
            continue;
        }
        if let Some((name, _)) = relative.split_once('/') {
            let path = format!("{prefix}{name}/");
            rows.entry(path.clone()).or_insert_with(|| Entry {
                name: name.into(),
                path,
                kind: "directory",
                size: None,
                mode: None,
            });
            continue;
        }
        let (kind, size, default_mode) = if file.is_dir() {
            ("directory", None, 0o777)
        } else {
            ("file", Some(file.size()), 0o666)
        };
        rows.insert(
            name.to_string(),
            Entry {
                name: relative.into(),
                path: name.into_owned(),
                kind,
                size,
                mode: Some(format!(
                    "{:06o}",
                    file.unix_mode().unwrap_or(default_mode) & 0o777
                )),
            },
        );
    }
    if !found {
        return Err(missing());
    }
    let mut rows: Vec<_> = rows.into_values().collect();
    // CE 19.6.2 returns immediate children in either mode. Without recursive,
    // it groups directories ahead of files before paginating.
    if !recursive {
        rows.sort_by_key(|entry| entry.size.is_some());
    }
    Ok(rows)
}
