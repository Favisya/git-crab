use crate::{
    access::{WebError, WebResult},
    ci::remote::{registry_get, registry_request},
};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::sync::Semaphore;
use url::Url;

const BODY_LIMIT: usize = 512 * 1024;
const OFFSET_PAGE_SIZE: u32 = 500;
const OFFSET_MAX_PAGES: usize = 20;
const OFFSET_MAX_TAGS: usize = OFFSET_MAX_PAGES * OFFSET_PAGE_SIZE as usize;
static REQUESTS: Semaphore = Semaphore::const_new(8);

pub(super) fn unavailable() -> WebError {
    WebError(
        StatusCode::SERVICE_UNAVAILABLE,
        "Registry tag listing unavailable",
    )
}

fn offset_limit(metadata: bool) -> WebError {
    WebError(
        StatusCode::UNPROCESSABLE_ENTITY,
        if metadata {
            "Registry offset pagination limit exceeded; use keyset pagination"
        } else {
            "Registry offset pagination limit exceeded; enable metadata database to use keyset pagination"
        },
    )
}

pub(super) fn valid_cursor(cursor: &str) -> bool {
    !cursor.is_empty() && cursor.len() <= 1024 && !cursor.chars().any(char::is_control)
}

#[derive(Deserialize, PartialEq, Eq)]
pub(super) struct Tag {
    pub(super) name: String,
    pub(super) digest: Option<String>,
    pub(super) created_at: Option<DateTime<Utc>>,
    pub(super) updated_at: Option<DateTime<Utc>>,
    pub(super) published_at: Option<DateTime<Utc>>,
}

impl Tag {
    pub(super) fn changed_at(&self) -> Option<DateTime<Utc>> {
        self.updated_at.or(self.created_at)
    }
}

#[derive(Deserialize)]
struct DistributionTags {
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RegistryErrors {
    errors: Vec<RegistryError>,
}

#[derive(Deserialize)]
struct RegistryError {
    code: String,
}

pub(super) enum Mode<'a> {
    Offset,
    Keyset {
        size: u32,
        sort: &'a str,
        cursor: Option<&'a str>,
    },
}

pub(super) struct Tags {
    pub(super) entries: Vec<Tag>,
    pub(super) metadata: bool,
    pub(super) next: Option<String>,
}

pub(super) async fn tags(
    origin: &Url,
    repository: &str,
    token: &str,
    mode: Mode<'_>,
) -> WebResult<Tags> {
    tokio::time::timeout(
        Duration::from_secs(8),
        fetch(origin, repository, token, mode),
    )
    .await
    .map_err(|_| unavailable())?
}

async fn metadata(origin: &Url, token: &str) -> WebResult<bool> {
    let capability = origin.join("/gitlab/v1/").map_err(|_| unavailable())?;
    let (status, _, _) = registry_get(&capability, token, BODY_LIMIT)
        .await
        .map_err(|_| unavailable())?;
    match status {
        200 => Ok(true),
        404 => Ok(false),
        _ => Err(unavailable()),
    }
}

async fn fetch(origin: &Url, repo: &str, token: &str, mode: Mode<'_>) -> WebResult<Tags> {
    let _slot = REQUESTS.acquire().await.map_err(|_| unavailable())?;
    let metadata = metadata(origin, token).await?;
    let url = if metadata {
        endpoint(
            origin,
            &["gitlab", "v1", "repositories"],
            repo,
            &["tags", "list", ""],
        )?
    } else {
        endpoint(origin, &["v2"], repo, &["tags", "list"])?
    };

    match mode {
        Mode::Keyset { size, sort, cursor } => {
            if !metadata {
                return Err(WebError(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "Registry metadata database required",
                ));
            }
            page(&url, token, metadata, size, Some(sort), cursor).await
        }
        Mode::Offset => {
            let mut cursor = None;
            let mut entries = Vec::new();
            for _ in 0..OFFSET_MAX_PAGES {
                let current = page(
                    &url,
                    token,
                    metadata,
                    OFFSET_PAGE_SIZE,
                    None,
                    cursor.as_deref(),
                )
                .await?;
                if entries.len() + current.entries.len() > OFFSET_MAX_TAGS {
                    return Err(offset_limit(metadata));
                }
                entries.extend(current.entries);
                let Some(next) = current.next else {
                    return Ok(Tags {
                        entries,
                        next: None,
                        metadata,
                    });
                };
                if cursor.as_ref() == Some(&next) {
                    return Err(unavailable());
                }
                cursor = Some(next);
            }
            Err(offset_limit(metadata))
        }
    }
}

async fn page(
    endpoint: &Url,
    token: &str,
    metadata: bool,
    size: u32,
    sort: Option<&str>,
    cursor: Option<&str>,
) -> WebResult<Tags> {
    let mut url = endpoint.clone();
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("n", &size.to_string());
        if let Some(sort) = sort {
            query.append_pair("sort", sort);
        }
        if let Some(cursor) = cursor {
            query.append_pair("last", cursor);
        }
    }
    let (status, links, body) = registry_get(&url, token, BODY_LIMIT)
        .await
        .map_err(|_| unavailable())?;
    if status == 404
        && serde_json::from_slice::<RegistryErrors>(&body).is_ok_and(|response| {
            response
                .errors
                .iter()
                .any(|error| error.code == "NAME_UNKNOWN")
        })
    {
        return Ok(Tags {
            entries: Vec::new(),
            metadata,
            next: None,
        });
    }
    if status == 400 && cursor.is_some() {
        return Err(super::super::bad_request("Invalid registry tag cursor"));
    }
    if status != 200 {
        return Err(unavailable());
    }
    let entries: Vec<Tag> = if metadata {
        serde_json::from_slice(&body).map_err(|_| unavailable())?
    } else {
        serde_json::from_slice::<DistributionTags>(&body)
            .map_err(|_| unavailable())?
            .tags
            .unwrap_or_default()
            .into_iter()
            .map(|name| Tag {
                name,
                digest: None,
                created_at: None,
                updated_at: None,
                published_at: None,
            })
            .collect()
    };
    // The pinned Registry ignores the requested page size in filesystem mode.
    if !metadata && entries.len() > OFFSET_MAX_TAGS {
        return Err(offset_limit(metadata));
    }
    if (metadata && entries.len() > size as usize)
        || entries.iter().any(|tag| !valid_tag(&tag.name))
    {
        return Err(unavailable());
    }
    let next = next_cursor(endpoint, &links)?;
    Ok(Tags {
        entries,
        metadata,
        next,
    })
}

fn endpoint(origin: &Url, prefix: &[&str], repo: &str, suffix: &[&str]) -> WebResult<Url> {
    let mut url = origin.clone();
    url.path_segments_mut()
        .map_err(|_| unavailable())?
        .clear()
        .extend(prefix.iter().copied())
        .extend(repo.split('/'))
        .extend(suffix.iter().copied());
    Ok(url)
}

// A legacy Registry exposes publication dates through the image configuration.
pub(super) async fn legacy_tag(
    origin: &Url,
    repo: &str,
    token: &str,
    tag: &str,
) -> WebResult<Option<Tag>> {
    let url = endpoint(origin, &["v2"], repo, &["manifests", tag])?;
    let _slot = REQUESTS.acquire().await.map_err(|_| unavailable())?;
    let (status, _, body) = registry_get(&url, token, BODY_LIMIT)
        .await
        .map_err(|_| unavailable())?;
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(unavailable());
    }
    let digest = format!("sha256:{:x}", Sha256::digest(&body));
    let manifest: serde_json::Value = serde_json::from_slice(&body).map_err(|_| unavailable())?;
    let created_at = if let Some(config) = manifest["config"]["digest"].as_str() {
        let hash = config.strip_prefix("sha256:").ok_or_else(unavailable)?;
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(unavailable());
        }
        let blob = endpoint(origin, &["v2"], repo, &["blobs", config])?;
        let (status, _, config) = registry_get(&blob, token, 256 * 1024)
            .await
            .map_err(|_| unavailable())?;
        if status != 200 {
            return Err(unavailable());
        }
        let fields: serde_json::Value =
            serde_json::from_slice(&config).map_err(|_| unavailable())?;
        fields["created"]
            .as_str()
            .and_then(|date| date.parse().ok())
    } else {
        None
    };
    Ok(Some(Tag {
        name: tag.to_owned(),
        digest: Some(digest),
        created_at,
        updated_at: None,
        published_at: None,
    }))
}

pub(super) async fn tag(
    origin: &Url,
    repo: &str,
    token: &str,
    tag: &str,
) -> WebResult<Option<Tag>> {
    if metadata(origin, token).await? {
        by_name(origin, repo, token, tag).await
    } else {
        legacy_tag(origin, repo, token, tag).await
    }
}

pub(super) async fn by_name(
    origin: &Url,
    repo: &str,
    token: &str,
    tag: &str,
) -> WebResult<Option<Tag>> {
    let mut url = endpoint(
        origin,
        &["gitlab", "v1", "repositories"],
        repo,
        &["tags", "list", ""],
    )?;
    url.query_pairs_mut()
        .append_pair("name_exact", tag)
        .append_pair("n", "1");
    let (status, _, body) = registry_get(&url, token, BODY_LIMIT)
        .await
        .map_err(|_| unavailable())?;
    match status {
        200 => {
            let entries: Vec<Tag> = serde_json::from_slice(&body).map_err(|_| unavailable())?;
            match entries.as_slice() {
                [] => Ok(None),
                [entry] if entry.name == tag => Ok(entries.into_iter().next()),
                _ => Err(unavailable()),
            }
        }
        404 => Ok(None),
        _ => Err(unavailable()),
    }
}

pub(super) async fn delete(origin: &Url, repo: &str, token: &str, tag: &str) -> WebResult<bool> {
    let url = endpoint(origin, &["v2"], repo, &["manifests", tag])?;
    let _slot = REQUESTS.acquire().await.map_err(|_| unavailable())?;
    let (status, _, body) = registry_request(&url, token, 8192, "DELETE")
        .await
        .map_err(|_| unavailable())?;
    match status {
        202 | 204 => Ok(true),
        404 if serde_json::from_slice::<RegistryErrors>(&body).is_ok_and(|response| {
            response.errors.iter().any(|error| {
                matches!(
                    error.code.as_str(),
                    "NAME_UNKNOWN" | "TAG_UNKNOWN" | "MANIFEST_UNKNOWN"
                )
            })
        }) =>
        {
            Ok(false)
        }
        401 if serde_json::from_slice::<RegistryErrors>(&body).is_ok_and(|response| {
            response.errors.iter().any(|error| {
                matches!(
                    error.code.as_str(),
                    "PROTECTED_TAG" | "PROTECTED_MANIFEST" | "IMMUTABLE_TAG"
                )
            })
        }) =>
        {
            Err(WebError(StatusCode::FORBIDDEN, "Registry denied deletion"))
        }
        400 | 403 => Err(WebError(StatusCode::FORBIDDEN, "Registry denied deletion")),
        _ => Err(unavailable()),
    }
}

pub(super) fn valid_tag(name: &str) -> bool {
    name.len() <= 128
        && name
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

fn next_cursor(endpoint: &Url, links: &str) -> WebResult<Option<String>> {
    let mut next = None;
    for link in links
        .split(',')
        .map(str::trim)
        .filter(|link| !link.is_empty())
    {
        let (target, fields) = link
            .strip_prefix('<')
            .and_then(|link| link.split_once('>'))
            .ok_or_else(unavailable)?;
        if fields
            .split(';')
            .any(|field| matches!(field.trim(), "rel=\"next\"" | "rel=next"))
            && next.replace(target).is_some()
        {
            return Err(unavailable());
        }
    }
    let Some(target) = next else {
        return Ok(None);
    };
    let link = endpoint.join(target).map_err(|_| unavailable())?;
    if link.origin() != endpoint.origin()
        || link.path() != endpoint.path()
        || !link.username().is_empty()
        || link.password().is_some()
    {
        return Err(unavailable());
    }
    let mut cursors = link
        .query_pairs()
        .filter_map(|(name, value)| (name == "last").then_some(value));
    let cursor = cursors
        .next()
        .filter(|value| valid_cursor(value))
        .ok_or_else(unavailable)?;
    if cursors.next().is_some() {
        return Err(unavailable());
    }
    Ok(Some(cursor.into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_next_link_is_local_and_preserves_opaque_cursor() {
        let endpoint =
            Url::parse("https://registry.test/gitlab/v1/repositories/owner/image/tags/list/")
                .unwrap();
        let link =
            "</gitlab/v1/repositories/owner/image/tags/list/?n=1&last=foo%2Bbar%3D>; rel=\"next\"";
        assert_eq!(
            next_cursor(&endpoint, link).ok().flatten().as_deref(),
            Some("foo+bar=")
        );
        assert!(next_cursor(&endpoint, &link.replace("</", "<https://another.test/")).is_err());
        assert!(next_cursor(&endpoint, &link.replace("/image/", "/other/")).is_err());
    }
}
