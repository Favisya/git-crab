use super::Push;
use crate::{
    App,
    access::{WebError, WebResult, internal},
    repository::{LIST_LIMIT, Repo},
    v4::{commit_details, webhooks},
};
use anyhow::Result;
use axum::http::StatusCode;
use chrono::{DateTime, SecondsFormat};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

const ZERO: &str = "0000000000000000000000000000000000000000";
const REF_COMMITS_LIMIT: &str = "--max-count=20";

#[derive(Serialize, Deserialize)]
pub(super) struct RefChange {
    before: String,
    after: String,
    r#ref: String,
}

impl From<&Push> for RefChange {
    fn from(event: &Push) -> Self {
        let namespace = if event.tag { "tags" } else { "heads" };
        Self {
            before: event.before.as_deref().unwrap_or(ZERO).to_owned(),
            after: event.after.as_deref().unwrap_or(ZERO).to_owned(),
            r#ref: format!("refs/{namespace}/{}", event.branch),
        }
    }
}

fn web_error(error: WebError) -> anyhow::Error {
    anyhow::anyhow!(error.1)
}

pub(super) async fn enqueue(
    app: &App,
    conn: &mut PgConnection,
    repo: &Repo,
    event: &Push,
    count: i64,
) -> Result<()> {
    let kind = if event.tag { "tag_push" } else { "push" };
    let ref_hook = !event.skip_ref_webhook && webhooks::subscribed(conn, repo.id, kind).await?;
    let repository_hook = event.webhook_changes.is_some()
        && webhooks::subscribed(conn, repo.id, "repository_update").await?;
    if !ref_hook && !repository_hook {
        return Ok(());
    }
    let project = webhooks::payload::project(app, conn, repo.id)
        .await
        .map_err(web_error)?;
    let user = webhooks::payload::user(app, conn, &event.actor)
        .await
        .map_err(web_error)?;
    if ref_hook {
        match ref_payload(repo, event, kind, count, &project, &user).await {
            Ok(payload) => webhooks::enqueue(conn, repo.id, kind, &payload).await?,
            Err(WebError(StatusCode::PAYLOAD_TOO_LARGE, _)) => {
                // Unsendable Git metadata must not block the durable receipt and pipeline.
                eprintln!(
                    "{kind} webhook data exceeds the limit for push {}",
                    event.id
                );
            }
            Err(error) => return Err(web_error(error)),
        }
    }
    if repository_hook && let Some(changes) = &event.webhook_changes {
        // GitLab only includes the primary address in this instance-admin event.
        let email: Option<String> =
            sqlx::query_scalar("SELECT primary_email FROM accounts WHERE username=$1")
                .bind(&event.actor)
                .fetch_optional(&mut *conn)
                .await?
                .flatten();
        let refs: Vec<_> = changes.iter().map(|change| &change.r#ref).collect();
        let payload = json!({
            "event_name": "repository_update",
            "user_id": user["id"],
            "user_name": user["name"],
            "user_email": email,
            "user_avatar": user["avatar_url"],
            "project_id": project["id"],
            "project": project,
            "changes": changes,
            "refs": refs,
        });
        webhooks::enqueue(conn, repo.id, "repository_update", &payload).await?;
    }
    Ok(())
}

async fn ref_payload(
    repo: &Repo,
    event: &Push,
    kind: &str,
    count: i64,
    project: &Value,
    user: &Value,
) -> WebResult<Value> {
    let commit_url = project["web_url"]
        .as_str()
        .ok_or_else(|| internal("missing webhook project URL"))?;
    let commits = commits(repo, event, commit_url).await?;
    let message = if event.tag {
        tag_message(repo, event.after.as_deref()).await?
    } else {
        None
    };
    let change = RefChange::from(event);
    Ok(json!({
        "object_kind": kind,
        "event_name": kind,
        "before": change.before,
        "after": change.after,
        "ref": change.r#ref,
        "ref_protected": event.protected,
        "checkout_sha": event.git_commit(),
        "message": message,
        "user_id": user["id"],
        "user_name": user["name"],
        "user_username": user["username"],
        "user_email": user["email"],
        "user_avatar": user["avatar_url"],
        "project_id": project["id"],
        "project": project,
        "commits": commits,
        "total_commits_count": count,
        "push_options": {},
        "repository": {
            "name": project["name"], "url": project["url"], "description": project["description"],
            "homepage": project["homepage"], "git_http_url": project["git_http_url"],
            "git_ssh_url": project["git_ssh_url"], "visibility_level": project["visibility_level"]
        }
    }))
}

async fn commit_ids(repo: &Repo, event: &Push) -> WebResult<Vec<String>> {
    let Some(tip) = event.git_commit() else {
        return Ok(Vec::new());
    };
    if event.tag {
        return Ok(vec![tip.to_owned()]);
    }
    let range = event
        .base
        .as_ref()
        .map_or_else(|| tip.to_owned(), |base| format!("{base}..{tip}"));
    let bytes = repo
        .read(&["rev-list", REF_COMMITS_LIMIT, &range, "--"], 20 * 41)
        .await?;
    Ok(std::str::from_utf8(&bytes)
        .map_err(internal)?
        .lines()
        .rev()
        .map(str::to_owned)
        .collect())
}

async fn commits(repo: &Repo, event: &Push, project: &str) -> WebResult<Vec<Value>> {
    let ids = commit_ids(repo, event).await?;
    let mut details = commit_details(repo, &ids).await?;
    let mut commits = Vec::with_capacity(ids.len());
    for id in ids {
        let commit = details
            .remove(&id)
            .ok_or_else(|| internal("missing pushed commit"))?;
        let parent = commit["parent_ids"]
            .as_array()
            .and_then(|parents| parents.first())
            .and_then(Value::as_str);
        let (added, modified, removed) = paths(repo, parent, &id).await?;
        let message = commit["message"]
            .as_str()
            .ok_or_else(|| internal("missing commit message"))?;
        let date = commit["committed_date"]
            .as_str()
            .ok_or_else(|| internal("missing commit date"))?;
        let timestamp = DateTime::parse_from_rfc3339(date)
            .map(|date| date.to_rfc3339_opts(SecondsFormat::Secs, false))
            .unwrap_or_else(|_| date.to_owned());
        commits.push(json!({
            "id": id, "message": message, "title": commit_title(message), "timestamp": timestamp,
            "url": format!("{project}/-/commit/{id}"),
            "author": {"name": commit["author_name"], "email": commit["author_email"]},
            "added": added, "modified": modified, "removed": removed
        }));
    }
    Ok(commits)
}

fn commit_title(message: &str) -> String {
    if message.trim().is_empty() {
        return "No commit message".to_owned();
    }
    let title = message.split(['\r', '\n']).next().unwrap_or_default();
    if title.chars().count() < 100 {
        return title.to_owned();
    }
    let prefix: String = title.chars().take(78).collect();
    format!(
        "{}...",
        prefix
            .rsplit_once(' ')
            .map_or(prefix.as_str(), |(text, _)| text)
    )
}

async fn paths(
    repo: &Repo,
    parent: Option<&str>,
    id: &str,
) -> WebResult<(Vec<String>, Vec<String>, Vec<String>)> {
    let mut args = vec![
        "diff-tree",
        "--no-commit-id",
        "--no-ext-diff",
        "--name-status",
        "-z",
        "-r",
        "--find-renames=50%",
    ];
    args.push(parent.unwrap_or("--root"));
    args.extend([id, "--"]);
    let data = repo.read(&args, LIST_LIMIT).await?;
    let mut fields = data.split(|byte| *byte == 0);
    let mut added = Vec::new();
    let mut modified = Vec::new();
    let mut removed = Vec::new();
    while let Some(status) = fields.next().filter(|field| !field.is_empty()) {
        let path = fields
            .next()
            .ok_or_else(|| internal("missing changed path"))?;
        let kind = status[0];
        let path = if matches!(kind, b'R' | b'C') {
            fields
                .next()
                .ok_or_else(|| internal("missing renamed path"))?
        } else {
            path
        };
        let target = match kind {
            b'A' | b'R' => &mut added,
            b'D' => &mut removed,
            _ => &mut modified,
        };
        target.push(String::from_utf8_lossy(path).into_owned());
    }
    Ok((added, modified, removed))
}

async fn tag_message(repo: &Repo, oid: Option<&str>) -> WebResult<Option<String>> {
    let Some(oid) = oid else {
        return Ok(None);
    };
    let Some(raw) = repo.output(&["cat-file", "tag", oid], LIST_LIMIT).await? else {
        return Ok(Some(String::new()));
    };
    let decoded = String::from_utf8_lossy(&raw);
    Ok(decoded
        .split_once("\n\n")
        .map(|(_, message)| message.trim_end_matches(['\r', '\n']).to_owned()))
}
