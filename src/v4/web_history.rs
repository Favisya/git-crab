use super::{Project, history::web_commits, web_repository::stock_shell};
use crate::{
    App,
    access::{WebResult, internal},
    repository::{LIST_LIMIT, Repo},
    web::escape,
};
use axum::{
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use std::collections::HashMap;

const STOCK_ASSETS: &str = concat!(
    r#"<link rel="stylesheet" href="/assets/page_bundles/merge_request-60be75ba6329411b74e4ee35e780114ea7bf56a0ed04d8194322aa1628644d5f.css">"#,
    r#"<script defer src="/assets/webpack/63819.357202a3.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/8752.aac4d7fe.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/91959.29e04020.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/31373.8f38d1a9.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/pages.projects.commits.show.a36ea695.chunk.js"></script>"#,
);

pub(super) struct Revision<'a> {
    pub(super) reference: &'a str,
    pub(super) path: &'a str,
    pub(super) is_file: bool,
    pub(super) ambiguous: bool,
}

pub(super) async fn authors(
    app: &App,
    rows: &[Value],
) -> WebResult<HashMap<String, (i64, String, String)>> {
    let addresses = rows
        .iter()
        .filter_map(|row| row["author_email"].as_str())
        .filter(|address| !address.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if addresses.is_empty() {
        return Ok(HashMap::new());
    }
    let accounts: Vec<(String, i64, String, String)> = sqlx::query_as(
        "SELECT lower(primary_email),api_id,username,coalesce(display_name,username) FROM accounts
         WHERE lower(primary_email)=ANY($1)",
    )
    .bind(addresses)
    .fetch_all(&app.db)
    .await
    .map_err(internal)?;
    Ok(accounts
        .into_iter()
        .map(|(address, id, username, name)| (address, (id, username, name)))
        .collect())
}

pub(super) async fn tags(repo: &Repo) -> WebResult<HashMap<String, Vec<String>>> {
    let raw = repo
        .read(
            &[
                "for-each-ref",
                "--format=%(objectname)%09%(*objectname)%09%(refname:strip=2)",
                "refs/tags",
            ],
            LIST_LIMIT,
        )
        .await?;
    let mut tags: HashMap<String, Vec<String>> = HashMap::new();
    for line in String::from_utf8_lossy(&raw).lines() {
        let mut fields = line.splitn(3, '\t');
        if let (Some(id), Some(peeled), Some(name)) = (fields.next(), fields.next(), fields.next())
        {
            let sha = if peeled.is_empty() { id } else { peeled };
            tags.entry(sha.to_owned())
                .or_default()
                .push(name.to_owned());
        }
    }
    Ok(tags)
}

pub(super) async fn page(
    app: &App,
    headers: &HeaderMap,
    project: &Project,
    repo: &Repo,
    revision: Revision<'_>,
) -> WebResult<Response> {
    let ref_name = revision
        .reference
        .strip_prefix("refs/")
        .and_then(|qualified| qualified.split_once('/'));
    let (kind, name) = ref_name.unwrap_or(("", revision.reference));
    let project_root = repo
        .project_url
        .as_ref()
        .ok_or_else(|| internal("missing project URL"))?;
    let base_path = format!("{}/-/commits", project_root.path());
    let encoded_ref = name
        .split('/')
        .map(|part| url::form_urlencoded::byte_serialize(part.as_bytes()).collect::<String>())
        .collect::<Vec<_>>()
        .join("/");
    let mut browse_files = project_root.clone();
    browse_files
        .path_segments_mut()
        .map_err(|_| internal("Invalid project URL"))?
        .push("-")
        .push(if revision.is_file { "blob" } else { "tree" })
        .extend(name.split('/'))
        .extend(revision.path.split('/').filter(|part| !part.is_empty()));
    if !kind.is_empty() {
        browse_files.query_pairs_mut().append_pair("ref_type", kind);
    }
    let browse_files = &browse_files[url::Position::BeforePath..];
    let mut feed_path = project_root.clone();
    {
        let mut segments = feed_path
            .path_segments_mut()
            .map_err(|_| internal("Invalid project URL"))?;
        segments.push("-").push("commits").extend(name.split('/'));
        if !revision.path.is_empty() {
            segments.extend(revision.path.split('/'));
        }
    }
    feed_path.query_pairs_mut().append_pair("format", "atom");
    if !kind.is_empty() {
        feed_path.query_pairs_mut().append_pair("ref_type", kind);
    }
    let feed_path = &feed_path[url::Position::BeforePath..];
    let full_path = format!("{}/{}", project.owner, project.name);
    let title = format!(
        "Commits · {name} · {} / {}",
        project.namespace_full_name, project.display_name
    );
    let body = format!(
        r#"<div id="js-commit-list" data-project-full-path="{full_path}" data-project-root-path="{project_root}"
 data-project-path="{project_path}" data-project-id="{project_id}" data-escaped-ref="{encoded_ref}"
 data-ref-type="{kind}" data-root-ref="{root_ref}" data-browse-files-path="{browse_files}"
 data-commits-feed-path="{feed_path}" data-base-path="{base_path}"></div>
<div id="js-ambiguous-ref-modal" data-ambiguous="{ambiguous}" data-ref="{name}"></div>"#,
        full_path = escape(&full_path),
        project_root = escape(project_root.path()),
        project_path = escape(&project.name),
        project_id = project.api_id,
        root_ref = escape(&project.default_branch),
        browse_files = escape(browse_files),
        feed_path = escape(feed_path),
        base_path = escape(&base_path),
        ambiguous = revision.ambiguous,
        name = escape(name),
    );
    stock_shell::render(
        app,
        project,
        &repo.actor,
        stock_shell::Page {
            lang: crate::sessions::page_locale(headers),
            active: "commits",
            body: &body,
            assets: STOCK_ASSETS,
            id: "projects:commits:show",
            type_id: &format!("{name}/{}", revision.path),
            title: &title,
            reference: Some((&encoded_ref, kind)),
            globals: None,
        },
    )
    .await
}

pub(super) async fn feed(
    project: &Project,
    repo: &Repo,
    sha: &str,
    path: &str,
) -> WebResult<Response> {
    let (commits, _) = web_commits(repo, sha, path, 40, 0).await?;
    let base = repo
        .project_url
        .as_ref()
        .ok_or_else(|| internal("missing project URL"))?;
    let updated = commits
        .first()
        .and_then(|row| row["committed_date"].as_str())
        .unwrap_or("1970-01-01T00:00:00Z");
    let mut body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"><id>{}</id><title>{} commits</title><link href="{}"/><updated>{}</updated>"#,
        escape(base.as_str()),
        escape(&project.display_name),
        escape(base.as_str()),
        escape(updated),
    );
    for row in commits {
        let field = |key| escape(row[key].as_str().unwrap_or_default());
        body.push_str(&format!(
            r#"<entry><id>{id}</id><title>{title}</title><link href="{url}"/><updated>{date}</updated><author><name>{author}</name></author><summary>{message}</summary></entry>"#,
            id = field("web_url"),
            title = field("title"),
            url = field("web_url"),
            date = field("committed_date"),
            author = field("author_name"),
            message = field("message"),
        ));
    }
    body.push_str("</feed>");
    Ok((
        [
            (header::CONTENT_TYPE, "application/atom+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response())
}
