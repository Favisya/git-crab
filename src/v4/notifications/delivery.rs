use super::{Target, groups};
use crate::{
    App,
    access::{WebResult, internal, missing},
    sessions::{recovery::send_mail, valid_email},
};
use axum::{
    extract::{Path, State},
    response::{Html, Redirect},
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;

pub(crate) async fn worker(app: App) {
    loop {
        match next(&app).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(_) => eprintln!("Could not process thread mail queue"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[derive(sqlx::FromRow)]
struct Letter {
    id: i64,
    project_name: String,
    project_path: String,
    issue_iid: Option<i64>,
    review_iid: Option<i64>,
    title: String,
    body: String,
    note: Option<i64>,
    address: String,
    author: String,
    reason: String,
}

impl Letter {
    fn render(&self, app: &App, reply: &str, unsubscribe: &str) -> String {
        let host = app.origin.host_str().unwrap_or("localhost");
        let (kind, reference) = match self.issue_iid {
            Some(iid) => ("issues", format!("#{iid}")),
            None => ("merge_requests", format!("!{}", self.review_iid.unwrap())),
        };
        let iid = self.issue_iid.or(self.review_iid).unwrap();
        let anchor = self
            .note
            .map_or_else(String::new, |id| format!("#note_{id}"));
        let url = format!("{}{}/-/{kind}/{iid}{anchor}", app.origin, self.project_path);
        let unsub = format!(
            "{}-/sent_notifications/{unsubscribe}/unsubscribe",
            app.origin
        );
        let reply = super::incoming::address(reply)
            .map_or_else(String::new, |email| format!("Reply-To: {email}\n"));
        let subject = format!("{} | {} ({reference})", self.project_name, self.title)
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect::<String>();
        format!(
            "From: GitCrab <noreply@{host}>\nTo: {}\n{reply}Subject: {subject}\n\
            Message-ID: <forge-notification-{}@{host}>\nAuto-Submitted: auto-generated\n\
            X-GitLab-NotificationReason: {}\nList-Unsubscribe: <{unsub}>\n\
            List-Unsubscribe-Post: List-Unsubscribe=One-Click\nMIME-Version: 1.0\n\
            Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n\
            @{}\n\n{}\n\n-- \nView it on GitCrab: {url}\nUnsubscribe: {unsub}\n",
            self.address, self.id, self.reason, self.author, self.body
        )
    }
}

async fn next(app: &App) -> WebResult<bool> {
    let mut tx = app.db.begin().await.map_err(internal)?;
    // Acquire the ancestry lock before any row that might be cascaded by a purge.
    groups::lock_shared(&mut tx).await?;
    let Some(id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM notification_deliveries WHERE next_attempt<=now() ORDER BY next_attempt,id
         LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    else {
        return Ok(false);
    };
    let message:Option<Letter>=sqlx::query_as(
        "SELECT d.id,p.owner||'/'||p.name AS project_path,coalesce(p.display_name,p.name) AS project_name,
           t.title,d.author,d.issue_iid,d.review_iid,coalesce(d.issue_note_id,d.review_note_id) AS note,
           CASE WHEN d.event IN ('close_issue','close_merge_request') THEN 'Closed'
                WHEN d.event IN ('reopen_issue','reopen_merge_request') THEN 'Reopened'
                ELSE coalesce(n.body,c.body,t.description) END AS body,addr.address,
           CASE WHEN d.username=d.author THEN 'own_activity' WHEN d.mentioned THEN 'mentioned' ELSE 'subscribed' END AS reason
         FROM notification_deliveries d JOIN projects p ON p.id=d.project_id
         JOIN accounts a ON a.username=d.username AND NOT a.blocked
         JOIN personal_targets t ON t.project_id=d.project_id AND
             ((t.kind='Issue' AND t.iid=d.issue_iid) OR (t.kind='MergeRequest' AND t.iid=d.review_iid))
         LEFT JOIN issue_notes n ON n.id=d.issue_note_id LEFT JOIN review_comments c ON c.id=d.review_note_id
         CROSS JOIN LATERAL forge_mail_address(d.username,d.project_id,d.issue_iid,d.review_iid,d.author,d.event,d.mentioned) addr(address)
         WHERE d.id=$1 AND addr.address IS NOT NULL AND p.deletion_marked_at IS NULL
           AND forge_thread_visible(d.username,d.project_id,d.issue_iid,d.review_iid,d.issue_note_id)
         FOR SHARE OF a,p")
        .bind(id).fetch_optional(&mut *tx).await.map_err(internal)?;
    let reply = Uuid::new_v4().simple().to_string();
    let unsubscribe = Uuid::new_v4().simple().to_string();
    let mut sent = false;
    let mut retry = false;
    if let Some(message) = message.filter(|m| valid_email(&m.address)) {
        sent = send_mail(&message.render(app, &reply, &unsubscribe))
            .await
            .is_ok();
        retry = !sent;
    }
    // A successful SMTP handoff cannot be rolled back. Message-ID stays the same
    // across a crash between sendmail's exit and commit.
    sqlx::query(
        "UPDATE notification_deliveries SET attempts=attempts+1,
           sent_at=CASE WHEN $2 THEN clock_timestamp() END,
           reply_digest=CASE WHEN $2 THEN $3::bytea END,unsubscribe_digest=CASE WHEN $2 THEN $4::bytea END,
           next_attempt=CASE WHEN $5 AND attempts<7 THEN clock_timestamp()+interval '2 seconds'*power(3,attempts) END
         WHERE id=$1")
        .bind(id).bind(sent).bind(Sha256::digest(reply).to_vec()).bind(Sha256::digest(unsubscribe).to_vec())
        .bind(retry).execute(&mut *tx).await.map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(true)
}

type Thread = (Uuid, Option<i64>, Option<i64>, String);

async fn lookup(db: &mut sqlx::PgConnection, token: String) -> WebResult<Thread> {
    sqlx::query_as(
        "SELECT project_id,issue_iid,review_iid,username FROM notification_deliveries
        WHERE unsubscribe_digest=$1 AND sent_at>now()-interval '2 years'",
    )
    .bind(Sha256::digest(token).to_vec())
    .fetch_optional(db)
    .await
    .map_err(internal)?
    .ok_or_else(missing)
}

pub(super) async fn confirm(
    State(app): State<App>,
    Path(token): Path<String>,
) -> WebResult<Html<&'static str>> {
    let mut conn = app.db.acquire().await.map_err(internal)?;
    lookup(&mut conn, token).await?;
    Ok(Html(
        r#"<!doctype html><meta name="referrer" content="no-referrer"><title>GitCrab</title>
        <form method="post"><button>Unsubscribe from this thread</button></form>"#,
    ))
}

pub(super) async fn unsubscribe(
    State(app): State<App>,
    Path(token): Path<String>,
) -> WebResult<Redirect> {
    let mut tx = app.db.begin().await.map_err(internal)?;
    let (project, issue, review, user) = lookup(&mut tx, token).await?;
    Target {
        project,
        issue,
        review,
    }
    .set(&mut tx, &user, false)
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Redirect::to("/users/sign_in"))
}
