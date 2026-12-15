pub(super) mod blame;
pub(super) mod edit;
use super::{readable_repository_for_content, tree::resolve};
use crate::{
    App,
    access::{WebResult, internal, missing},
    repository::{LIST_LIMIT, Repo, clean_path},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
pub(super) struct FileQuery {
    #[serde(rename = "ref")]
    reference: String,
}

struct Blob {
    id: String,
    executable: bool,
    commit: String,
    bytes: Vec<u8>,
}

pub(super) struct BlobEntry {
    pub(super) id: String,
    pub(super) mode: String,
}

pub(super) async fn lookup_blob(repo: &Repo, commit: &str, path: &str) -> WebResult<BlobEntry> {
    clean_path(path)?;
    let entry = repo
        .read(
            &["--literal-pathspecs", "ls-tree", "-z", commit, "--", path],
            8192,
        )
        .await?;
    let (meta, filename) =
        entry.split_at(entry.iter().position(|v| *v == b'\t').ok_or_else(missing)?);
    if filename.get(1..).and_then(|p| p.strip_suffix(&[0])) != Some(path.as_bytes()) {
        return Err(missing());
    }
    let mut fields = std::str::from_utf8(meta).map_err(internal)?.split(' ');
    let mode = fields
        .next()
        .ok_or_else(|| internal("missing tree entry mode"))?
        .to_owned();
    if fields.next() != Some("blob") {
        return Err(missing());
    }
    let id = fields
        .next()
        .ok_or_else(|| internal("invalid tree entry"))?
        .to_owned();
    Ok(BlobEntry { id, mode })
}

async fn read_blob(repo: &Repo, path: &str, reference: &str) -> WebResult<Blob> {
    clean_path(path)?;
    let commit = resolve(repo, Some(reference)).await?;
    let BlobEntry { id, mode } = lookup_blob(repo, &commit, path).await?;
    let bytes = repo.read(&["cat-file", "blob", &id], LIST_LIMIT).await?;
    Ok(Blob {
        id,
        executable: mode == "100755",
        commit,
        bytes,
    })
}

#[derive(Serialize)]
struct FileInfo<'a> {
    file_name: &'a str,
    file_path: &'a str,
    size: usize,
    encoding: &'static str,
    content_sha256: String,
    #[serde(rename = "ref")]
    reference: &'a str,
    blob_id: &'a str,
    commit_id: &'a str,
    last_commit_id: String,
    execute_filemode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct RawQuery {
    #[serde(rename = "ref")]
    reference: String,
    #[serde(default, deserialize_with = "super::boolean")]
    lfs: bool,
}
pub(super) async fn raw(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, path)): Path<(String, String)>,
    Query(q): Query<RawQuery>,
) -> WebResult<Response> {
    let (_, repo) = readable_repository_for_content(&app, &headers, &id).await?;
    raw_from_repo(&app, repo, &headers, &path, &q.reference, q.lfs).await
}

pub(super) async fn raw_from_repo(
    app: &App,
    repo: Repo,
    headers: &HeaderMap,
    path: &str,
    reference: &str,
    lfs: bool,
) -> WebResult<Response> {
    let blob = read_blob(&repo, path, reference).await?;
    if lfs
        && blob.bytes.len() <= 1024
        && let Some((oid, size)) = crate::lfs::pointers::pointer(&blob.bytes)
        && crate::lfs::enabled(app, repo.id).await?
    {
        return crate::lfs::download_object(repo, headers, oid, Some(size)).await;
    }
    let details = information(&repo, path, reference, &blob, false).await?;
    let mut response = add_metadata(().into_response(), &details)?;
    let (media, disposition) = raw_headers(details.file_name, &blob.bytes);
    let h = response.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(media),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        disposition.parse().map_err(internal)?,
    );
    h.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("max-age=0, private, must-revalidate, no-store, no-cache"),
    );
    h.insert(
        header::EXPIRES,
        header::HeaderValue::from_static("Fri, 01 Jan 1990 00:00:00 GMT"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    *response.body_mut() = blob.bytes.into();
    Ok(response)
}

fn raw_headers(name: &str, bytes: &[u8]) -> (&'static str, String) {
    let prefix = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(prefix);
    let start = text
        .trim_start_matches(['\u{feff}', ' ', '\r', '\n', '\t'])
        .to_ascii_lowercase();
    let (media, disposition) =
        if start.starts_with("<svg") || (start.starts_with("<?xml") && start.contains("<svg")) {
            ("image/svg+xml", "attachment")
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            ("image/png", "inline")
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            ("image/jpeg", "inline")
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            ("image/gif", "inline")
        } else if bytes.starts_with(b"%PDF-") {
            ("application/pdf", "inline")
        } else if !prefix
            .iter()
            .any(|c| matches!(c, 0..=8 | 11 | 14..=26 | 28..=31))
        {
            if start.starts_with("<!doctype html")
                || start.starts_with("<html")
                || start.starts_with("<?xml")
                || name.to_ascii_lowercase().ends_with(".xhtml")
            {
                return ("text/plain; charset=utf-8", "inline; filename=blob".into());
            }
            ("text/plain; charset=utf-8", "inline")
        } else {
            ("application/octet-stream", "attachment")
        };
    const FILENAME: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'.')
        .remove(b'-')
        .remove(b'_');
    let name = percent_encoding::utf8_percent_encode(name, FILENAME);
    (
        media,
        format!("{disposition}; filename=\"{name}\"; filename*=UTF-8''{name}"),
    )
}

pub(super) async fn file(
    State(app): State<App>,
    headers: HeaderMap,
    method: Method,
    Path((id, path)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
) -> WebResult<Response> {
    let (_, repo) = readable_repository_for_content(&app, &headers, &id).await?;
    let blob = read_blob(&repo, &path, &q.reference).await?;
    let details = information(&repo, &path, &q.reference, &blob, method != Method::HEAD).await?;
    if method != Method::HEAD {
        return Ok(Json(details).into_response());
    }
    add_metadata(().into_response(), &details)
}
async fn information<'a>(
    repo: &Repo,
    path: &'a str,
    reference: &'a str,
    blob: &'a Blob,
    include_content: bool,
) -> WebResult<FileInfo<'a>> {
    let last = repo
        .read(
            &[
                "--literal-pathspecs",
                "log",
                "-1",
                "--format=%H",
                &blob.commit,
                "--",
                path,
            ],
            128,
        )
        .await?;
    Ok(FileInfo {
        file_name: path.rsplit('/').next().unwrap_or(path),
        file_path: path,
        size: blob.bytes.len(),
        encoding: "base64",
        content_sha256: format!("{:x}", Sha256::digest(&blob.bytes)),
        reference,
        blob_id: &blob.id,
        commit_id: &blob.commit,
        last_commit_id: String::from_utf8_lossy(&last).trim().to_owned(),
        execute_filemode: blob.executable,
        content: include_content.then(|| STANDARD.encode(&blob.bytes)),
    })
}
fn add_metadata(mut response: Response, details: &FileInfo<'_>) -> WebResult<Response> {
    let fields = serde_json::to_value(details).map_err(internal)?;
    for (key, value) in fields
        .as_object()
        .ok_or_else(|| internal("invalid file metadata"))?
    {
        let header = header::HeaderName::from_bytes(
            format!("x-gitlab-{}", key.replace('_', "-")).as_bytes(),
        )
        .map_err(internal)?;
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        let value = header::HeaderValue::from_bytes(text.as_bytes())
            .or_else(|_| {
                percent_encoding::utf8_percent_encode(&text, percent_encoding::CONTROLS)
                    .to_string()
                    .parse()
            })
            .map_err(internal)?;
        response.headers_mut().insert(header, value);
    }
    Ok(response)
}

async fn blob_by_sha(app: &App, headers: &HeaderMap, id: &str, sha: &str) -> WebResult<Vec<u8>> {
    let (_, repo) = readable_repository_for_content(app, headers, id).await?;
    if sha.len() != 40 || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(missing());
    }
    if repo.read(&["cat-file", "-t", sha], 32).await? != b"blob\n" {
        return Err(missing());
    }
    repo.read(&["cat-file", "blob", sha], LIST_LIMIT).await
}

pub(super) async fn blob(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, sha)): Path<(String, String)>,
) -> WebResult<Response> {
    let bytes = blob_by_sha(&app, &headers, &id, &sha).await?;
    Ok(Json(serde_json::json!({"sha":sha.to_ascii_lowercase(), "size":bytes.len(),"encoding":"base64","content":STANDARD.encode(bytes)})).into_response())
}

pub(super) async fn raw_blob(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, sha)): Path<(String, String)>,
) -> WebResult<Response> {
    let bytes = blob_by_sha(&app, &headers, &id, &sha).await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}
