use super::{Pagination, bad_request, merge_requests::revision_context, profiles};
use crate::{
    App,
    access::{WebResult, internal},
};
use axum::{
    extract::{OriginalUri, Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum ReviewerIds {
    List(Vec<i64>),
    Text(String),
    Number(i64),
}

impl ReviewerIds {
    pub(crate) async fn apply(
        &self,
        conn: &mut PgConnection,
        project: Uuid,
        iid: i64,
        actor: &str,
    ) -> WebResult<()> {
        // FOSS accepts a single reviewer and considers only the first supplied ID.
        let selected = match self {
            Self::List(ids) => ids.first().copied().unwrap_or(0),
            Self::Number(id) => *id,
            Self::Text(s) if s.trim().is_empty() => 0,
            Self::Text(s) => s
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .parse()
                .map_err(|_| bad_request("Invalid reviewer ID"))?,
        };
        if selected == 0 {
            sqlx::query("DELETE FROM review_reviewers WHERE project_id=$1 AND review_iid=$2")
                .bind(project)
                .bind(iid)
                .execute(conn)
                .await
                .map_err(internal)?;
            return Ok(());
        }
        // Membership revocation takes the same account lock before publishing new grants.
        let user: Option<String> =
            sqlx::query_scalar("SELECT username FROM accounts WHERE api_id=$1 FOR NO KEY UPDATE")
                .bind(selected)
                .fetch_optional(&mut *conn)
                .await
                .map_err(internal)?;
        if let Some(user) = user {
            let stored = sqlx::query("INSERT INTO review_reviewers(project_id,review_iid,username)
                SELECT $1,$2,$3 WHERE EXISTS (SELECT FROM forge_readable_projects($3) WHERE id=$1)
                ON CONFLICT(project_id,review_iid) DO UPDATE SET username=excluded.username,
                created_at=clock_timestamp(),unapproved_sha=NULL WHERE review_reviewers.username<>excluded.username")
                .bind(project).bind(iid).bind(&user).execute(&mut *conn).await.map_err(internal)?;
            if stored.rows_affected() > 0 {
                super::personal::notify(
                    conn,
                    project,
                    super::metadata::Kind::Review,
                    iid,
                    &user,
                    actor,
                    "review_requested",
                )
                .await?;
            }
        }
        Ok(())
    }
}

fn user_card(app: &App, id: i64, username: &str, name: String) -> Value {
    let mut user = profiles::basic(app, id, username);
    user["name"] = Value::String(name);
    user
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, iid)): Path<(String, i64)>,
    OriginalUri(uri): OriginalUri,
    Query(paging): Query<Pagination>,
) -> WebResult<Response> {
    let page = paging.validate()?;
    let (repo, review, status) = revision_context(&app, &headers, &id, iid).await?;
    let head = status.revisions.as_ref().map(|r| r.head.as_str());
    let rows: Vec<(i64, String, String, DateTime<Utc>, String)> = sqlx::query_as(
        "SELECT u.api_id,u.username,coalesce(u.display_name,u.username),x.created_at, CASE WHEN a.head_sha=$4 THEN 'approved'
        WHEN x.unapproved_sha=$4 THEN 'unapproved' ELSE 'unreviewed' END
        FROM review_reviewers x JOIN accounts u ON u.username=x.username
        LEFT JOIN review_approvals a ON a.review_id=$3 AND a.username=x.username
        WHERE x.project_id=$1 AND x.review_iid=$2 AND EXISTS(
          SELECT FROM forge_readable_projects(x.username) p WHERE p.id=x.project_id)",
    )
    .bind(repo.id)
    .bind(iid)
    .bind(review)
    .bind(head)
    .fetch_all(&app.db)
    .await
    .map_err(internal)?;
    let cards: Vec<Value> = rows.into_iter().map(|(id, username, name, created, state)| {
        json!({"user": user_card(&app, id, &username, name), "state": state, "created_at": created})
    }).collect();
    let total = cards.len() as u64;
    page.response(&app.origin, &uri, page.slice(cards), total)
}

const REVIEW_PARTICIPANTS: &str = "FROM accounts u JOIN (
    SELECT username, min(priority) AS priority FROM (
        SELECT author AS username, 1 AS priority FROM reviews WHERE id=$1
        UNION ALL SELECT author, 1 FROM review_comments WHERE review_id=$1
        UNION ALL SELECT assignee_name, 1 FROM review_details WHERE id=$1
        UNION ALL SELECT x.username, 0 FROM review_reviewers x JOIN reviews r ON r.id=$1
            AND r.project_id=x.project_id AND r.iid=x.review_iid
            WHERE EXISTS(SELECT FROM forge_readable_projects(x.username) p WHERE p.id=x.project_id)
        UNION ALL SELECT username, 1 FROM review_approvals WHERE review_id=$1
    ) sources GROUP BY username
) people USING(username)";

pub(super) async fn participant_rows(
    db: &mut sqlx::PgConnection,
    review: Uuid,
    limit: i64,
    offset: i64,
) -> WebResult<Vec<(i64, String, String)>> {
    sqlx::query_as(&format!(
        "SELECT u.api_id,u.username,coalesce(u.display_name,u.username) {REVIEW_PARTICIPANTS}
         ORDER BY people.priority,u.api_id LIMIT $2 OFFSET $3"
    ))
    .bind(review)
    .bind(limit)
    .bind(offset)
    .fetch_all(db)
    .await
    .map_err(internal)
}

pub(super) async fn participants(
    State(app): State<App>,
    headers: HeaderMap,
    Path((id, iid)): Path<(String, i64)>,
    OriginalUri(uri): OriginalUri,
    Query(paging): Query<Pagination>,
) -> WebResult<Response> {
    let (project, _) = super::repository(&app, &headers, &id).await?;
    let review: Uuid = sqlx::query_scalar("SELECT id FROM reviews WHERE project_id=$1 AND iid=$2")
        .bind(project.id)
        .bind(iid)
        .fetch_optional(&app.db)
        .await
        .map_err(internal)?
        .ok_or_else(crate::access::missing)?;
    let page = paging.validate()?;
    let mut tx = super::issues::snapshot(&app.db).await?;
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {REVIEW_PARTICIPANTS}"))
        .bind(review)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let rows =
        participant_rows(&mut tx, review, i64::from(page.size), page.offset() as i64).await?;
    tx.commit().await.map_err(internal)?;
    page.response(
        &app.origin,
        &uri,
        rows.into_iter()
            .map(|(id, username, name)| user_card(&app, id, &username, name))
            .collect(),
        total as u64,
    )
}
