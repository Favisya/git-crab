use super::{
    Pagination, bad_request, input::Input, issues, lifecycle, profiles, readable_repository,
    review_changes, tree,
};
use crate::{
    App,
    access::{WebError, WebResult, internal, missing},
    repository::Repo,
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(sqlx::FromRow)]
struct Comment {
    id: i64,
    body: String,
    path: Option<String>,
    line: Option<i32>,
    line_type: Option<String>,
    author: String,
    author_id: i64,
    created_at: DateTime<Utc>,
}

impl Comment {
    fn json(self, app: &App) -> Value {
        json!({
            "note":self.body, "path":self.path, "line":self.line, "line_type":self.line_type,
            "author":profiles::basic(app,self.author_id,&self.author), "created_at":self.created_at,
        })
    }
}

struct CommentPosition<'a> {
    path: &'a str,
    line: i32,
    line_type: &'a str,
    diff: super::notes::webhook::LegacyDiff,
}

async fn resolve(repo: &Repo, reference: &str) -> WebResult<String> {
    match tree::resolve(repo, Some(reference)).await {
        Err(err) if err.0 == StatusCode::NOT_FOUND && (7..40).contains(&reference.len()) => {
            super::web_repository::resolve_sha(repo, reference).await
        }
        resolved => resolved,
    }
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((project, reference)): Path<(String, String)>,
    Query(paging): Query<Pagination>,
) -> WebResult<Response> {
    let page = paging.validate()?;
    let (_, repo) = readable_repository(&app, &headers, &project).await?;
    let sha = resolve(&repo, &reference).await?;
    let mut tx = issues::snapshot(&app.db).await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commit_comments WHERE project_id=$1 AND commit_sha=$2",
    )
    .bind(repo.id)
    .bind(&sha)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let items: Vec<Comment> = sqlx::query_as(
        "SELECT n.id,n.body,n.path,n.line,n.line_type,n.author,n.created_at,a.api_id AS author_id
         FROM commit_comments n JOIN accounts a ON a.username=n.author
         WHERE n.project_id=$1 AND n.commit_sha=$2 ORDER BY n.created_at,n.id LIMIT $3 OFFSET $4",
    )
    .bind(repo.id)
    .bind(&sha)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    page.response(
        &app.origin,
        &uri,
        items.into_iter().map(|n| n.json(&app)).collect(),
        total as u64,
    )
}

#[derive(Deserialize)]
pub(super) struct Create {
    note: Option<String>,
    path: Option<String>,
    line: Option<Value>,
    line_type: Option<String>,
}

impl Create {
    async fn position<'a>(
        &'a self,
        repo: &Repo,
        sha: &str,
    ) -> WebResult<Option<CommentPosition<'a>>> {
        let Some(path) = self.path.as_deref() else {
            return Ok(None);
        };
        let number = self
            .line
            .as_ref()
            .ok_or_else(|| bad_request("line is missing"))?;
        let line = number
            .as_i64()
            .or_else(|| number.as_str()?.parse::<i64>().ok())
            .ok_or_else(|| bad_request("line is invalid"))?;
        let kind = self
            .line_type
            .as_deref()
            .filter(|kind| matches!(*kind, "old" | "new"))
            .ok_or_else(|| bad_request("line_type must be old or new"))?;
        let Some(line) = i32::try_from(line).ok().filter(|line| *line > 0) else {
            return Ok(None);
        };
        let parent = review_changes::first_parent(repo, sha).await?;
        let bytes = review_changes::file_patch(repo, parent.as_deref(), sha, true).await?;
        Ok(
            review_changes::commit_line(&bytes, path, line, kind == "new")?.map(
                |(old, new, file)| CommentPosition {
                    path,
                    line,
                    line_type: kind,
                    diff: super::notes::webhook::LegacyDiff::new(path, old, new, file),
                },
            ),
        )
    }
}

pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path((project, reference)): Path<(String, String)>,
    input: Result<Input<Create>, Response>,
) -> WebResult<(StatusCode, Json<Value>)> {
    let (_, repo) = readable_repository(&app, &headers, &project).await?;
    if repo.actor.is_empty() {
        return Err(WebError(StatusCode::UNAUTHORIZED, "Credentials required"));
    }
    let Input(input) = input.map_err(|_| bad_request("Invalid comment parameters"))?;
    let note = input
        .note
        .as_deref()
        .ok_or_else(|| bad_request("note is missing"))?;
    issues::validate_text(note, 1024 * 1024, true)?;
    let sha = resolve(&repo, &reference).await?;
    let position = input.position(&repo, &sha).await?;
    let mut tx = app.db.begin().await.map_err(internal)?;
    lifecycle::writable(&mut tx, repo.id).await?;
    // Serialize the size check for this commit across independent HTTP workers.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array($1::uuid,$2::text)::text,923))")
        .bind(repo.id).bind(&sha).execute(&mut *tx).await.map_err(internal)?;
    let full: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM commit_comments WHERE project_id=$1 AND commit_sha=$2 OFFSET 4999)"
    ).bind(repo.id).bind(&sha).fetch_one(&mut *tx).await.map_err(internal)?;
    if full {
        return Err(bad_request("Maximum number of comments exceeded"));
    }
    let result: Option<Comment> = sqlx::query_as(
        "WITH inserted AS (
           INSERT INTO commit_comments(project_id,commit_sha,author,body,path,line,line_type)
           SELECT p.id,$2,$3,$4,$5,$6,$7 FROM forge_readable_projects($3) p WHERE p.id=$1
           RETURNING *)
         SELECT n.id,n.body,n.path,n.line,n.line_type,n.author,n.created_at,a.api_id AS author_id
         FROM inserted n JOIN accounts a ON a.username=n.author",
    )
    .bind(repo.id)
    .bind(&sha)
    .bind(&repo.actor)
    .bind(note)
    .bind(position.as_ref().map(|position| position.path))
    .bind(position.as_ref().map(|position| position.line))
    .bind(position.as_ref().map(|position| position.line_type))
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let comment = result.ok_or_else(missing)?;
    super::notes::webhook::commit(
        &app,
        &mut tx,
        &repo,
        &sha,
        comment.id,
        position.map(|position| position.diff),
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok((StatusCode::CREATED, Json(comment.json(&app))))
}
