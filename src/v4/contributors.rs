use super::{Pagination, bad_request, readable_repository, tree::resolve};
use crate::{
    App,
    access::{WebResult, internal},
    repository::{LIST_LIMIT, Repo},
};
use axum::{
    extract::{OriginalUri, Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Deserialize)]
pub(super) struct Options {
    #[serde(flatten)]
    pagination: Pagination,
    #[serde(rename = "ref")]
    reference: Option<String>,
    order_by: Option<String>,
    sort: Option<String>,
}

#[derive(Serialize)]
struct Contributor {
    name: String,
    email: String,
    commits: u32,
    additions: u32,
    deletions: u32,
}

async fn authors(repo: &Repo, revision: &str) -> WebResult<Vec<Contributor>> {
    let bytes = repo
        .read(
            &[
                "log",
                "--no-merges",
                "--max-count=2000",
                "--no-show-signature",
                "-z",
                "--format=%ae%x00%an",
                revision,
                "--",
            ],
            LIST_LIMIT,
        )
        .await?;
    let mut by_email: HashMap<String, usize> = HashMap::new();
    let mut contributors: Vec<Contributor> = Vec::new();
    let mut fields = bytes
        .strip_suffix(&[0])
        .unwrap_or(&bytes)
        .split(|b| *b == 0);
    if bytes.is_empty() {
        return Ok(contributors);
    }
    while let Some(email) = fields.next() {
        let email = String::from_utf8_lossy(email).into_owned();
        let name = String::from_utf8_lossy(
            fields
                .next()
                .ok_or_else(|| internal("incomplete author record"))?,
        );
        if let Some(&pos) = by_email.get(&email) {
            let entry = &mut contributors[pos];
            entry.commits += 1;
            if entry.name.trim().is_empty() {
                entry.name = name.into_owned();
            }
        } else {
            by_email.insert(email.clone(), contributors.len());
            contributors.push(Contributor {
                name: name.into_owned(),
                email,
                commits: 1,
                additions: 0,
                deletions: 0,
            });
        }
    }
    Ok(contributors)
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    OriginalUri(uri): OriginalUri,
    Query(opts): Query<Options>,
) -> WebResult<Response> {
    let (_, repo) = readable_repository(&app, &headers, &id).await?;
    let page = opts.pagination.validate()?;
    let revision = match opts.reference.as_deref() {
        Some(r) => Some(resolve(&repo, Some(r)).await?),
        None => repo.commit(None).await?,
    };
    let mut rows = match revision {
        Some(sha) => authors(&repo, &sha).await?,
        None => Vec::new(),
    };
    let descending = match opts.sort.as_deref().unwrap_or("asc") {
        "asc" => false,
        "desc" => true,
        _ => return Err(bad_request("Invalid contributor sort")),
    };
    let field = opts.order_by.as_deref().unwrap_or("commits");
    if !matches!(field, "commits" | "email" | "name") {
        return Err(bad_request("Invalid contributor order_by"));
    }
    rows.sort_by(|a, b| {
        let ord = match field {
            "name" => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            "email" => a.email.to_lowercase().cmp(&b.email.to_lowercase()),
            _ => a.commits.cmp(&b.commits),
        };
        if descending { ord.reverse() } else { ord }
    });
    let total = rows.len() as u64;
    page.response(&app.origin, &uri, page.slice(rows), total)
}
