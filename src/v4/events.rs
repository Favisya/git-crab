use super::{Pagination, bad_request, find};
use crate::{
    App,
    access::{WebResult, identify_v4, internal},
};
use axum::{
    extract::{OriginalUri, Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(super) struct List {
    action: Option<String>,
    target_type: Option<String>,
    before: Option<NaiveDate>,
    after: Option<NaiveDate>,
    sort: Option<String>,
    #[serde(flatten)]
    page: Pagination,
}

#[derive(sqlx::FromRow)]
struct Event {
    id: i64,
    actor: String,
    author_id: i64,
    created_at: DateTime<Utc>,
    branch: Option<String>,
    tag: bool,
    review_id: Option<i64>,
    review_iid: Option<i64>,
    review_title: Option<String>,
    review_action: Option<String>,
    old_oid: Option<String>,
    new_oid: Option<String>,
    commit_count: i64,
    commit_title: Option<String>,
}

impl Event {
    fn json(self, app: &App, project: &super::Project) -> Value {
        let (name, action) = if self.new_oid.is_none() {
            ("deleted", "removed")
        } else if self.old_oid.is_none() {
            ("pushed new", "created")
        } else {
            ("pushed to", "pushed")
        };
        let author = json!({"id":self.author_id,"username":self.actor,"name":self.actor,
            "state":"active","locked":false,"public_email":Value::Null,"avatar_url":Value::Null,
            "web_url":super::groups::web_url(app,"user",&self.actor)});
        if let Some(action) = self.review_action {
            return json!({"id":self.id,"project_id":project.api_id,"action_name":action,
                "target_id":self.review_id,"target_iid":self.review_iid,"target_type":"MergeRequest",
                "target_title":self.review_title,"author_id":self.author_id,"author_username":self.actor,
                "author":author,"created_at":self.created_at,"imported":false,"imported_from":"none"});
        }
        json!({"id":self.id,"project_id":project.api_id,"action_name":name,"target_id":project.api_id,
            "target_iid":project.api_id,"target_type":"Project","target_title":project.display_name,
            "author_id":self.author_id,"author_username":self.actor,"author":author,"created_at":self.created_at,
            "imported":false,"imported_from":"none","push_data":{"action":action,"ref_type":if self.tag {"tag"} else {"branch"},
            "ref":self.branch,"commit_count":self.commit_count,"commit_from":self.old_oid,"commit_to":self.new_oid,
            "commit_title":self.commit_title,"ref_count":Value::Null}})
    }
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    OriginalUri(uri): OriginalUri,
    Query(q): Query<List>,
) -> WebResult<Response> {
    let actor = identify_v4(&app.db, &headers).await?;
    let project = find(&app, &actor, &id).await?;
    let page = q.page.validate()?;
    let order = match q.sort.as_deref().unwrap_or("desc") {
        "asc" => "ASC",
        "desc" => "DESC",
        _ => return Err(bad_request("Invalid sort")),
    };
    let target = q.target_type.as_deref().unwrap_or("all");
    if !matches!(
        target,
        "all"
            | "issue"
            | "milestone"
            | "merge_request"
            | "note"
            | "project"
            | "snippet"
            | "user"
            | "wiki"
            | "design"
    ) {
        return Err(bad_request("Invalid target type"));
    }
    let action = match q.action.as_deref() {
        Some("merged") => "accepted",
        Some("created") => "opened",
        Some("pushed") => "push",
        Some(
            "updated" | "closed" | "reopened" | "commented" | "joined" | "left" | "destroyed"
            | "expired" | "approved" | "transferred",
        ) => "other",
        // CE ignores unrecognised action filters, including the display name "accepted".
        _ => "all",
    };
    const SOURCE: &str = "FROM (
        SELECT e.id,e.actor,e.created_at,e.branch,e.tag,e.old_oid,e.new_oid,e.commit_count,e.commit_title,
          NULL::bigint AS review_id,NULL::bigint AS review_iid,NULL::text AS review_title,NULL::text AS review_action
        FROM push_events e WHERE e.project_id=$1 AND $4 IN ('all','project') AND $5 IN ('all','push')
        UNION ALL
        SELECT a.id,a.actor,a.created_at,NULL,false,NULL,NULL,0,NULL,r.api_id,r.iid,r.title,a.action
        FROM reviews r JOIN review_activity a ON a.review_id=r.id
        WHERE r.project_id=$1 AND $4 IN ('all','merge_request') AND ($5='all' OR $5=a.action)
          AND forge_merge_requests_available($1,$6)
        ) e WHERE ($2::date IS NULL OR e.created_at < ($2::date::timestamp AT TIME ZONE 'UTC'))
          AND ($3::date IS NULL OR e.created_at >= (($3::date+1)::timestamp AT TIME ZONE 'UTC'))";
    let mut tx = app.db.begin().await.map_err(internal)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {SOURCE}"))
        .bind(project.id)
        .bind(q.before)
        .bind(q.after)
        .bind(target)
        .bind(action)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let sql = format!(
        "SELECT e.*,a.api_id AS author_id FROM (SELECT e.* {SOURCE} ORDER BY e.created_at {order},e.id {order} LIMIT $7 OFFSET $8) e JOIN accounts a ON a.username=e.actor ORDER BY e.created_at {order}, e.id {order}"
    );
    let rows = sqlx::query_as::<_, Event>(&sql)
        .bind(project.id)
        .bind(q.before)
        .bind(q.after)
        .bind(target)
        .bind(action)
        .bind(&actor)
        .bind(i64::from(page.size))
        .bind(page.offset() as i64)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    page.response(
        &app.origin,
        &uri,
        rows.into_iter().map(|e| e.json(&app, &project)).collect(),
        total as u64,
    )
}
