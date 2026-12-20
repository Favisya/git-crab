use crate::{
    App,
    access::{Permission, WebResult, identify_v4, internal},
    repository::Repo,
};
use axum::{Json, extract::State, http::HeaderMap};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) async fn list(State(app): State<App>, headers: HeaderMap) -> WebResult<Json<Value>> {
    let actor = identify_v4(&app.db, &headers).await?;
    let mut body = json!({});
    for section in sections(&app, &actor, true, 8).await? {
        body[section.tab] = json!({"count":section.total,"items":section.items});
    }
    Ok(Json(body))
}

#[derive(sqlx::FromRow)]
pub(in crate::v4) struct Section {
    pub(in crate::v4) tab: String,
    pub(in crate::v4) total: i64,
    pub(in crate::v4) ids: Vec<i64>,
    items: Value,
}

pub(in crate::v4) async fn sections(
    app: &App,
    actor: &str,
    include_assigned: bool,
    size: i32,
) -> WebResult<Vec<Section>> {
    let projects: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT project_id FROM forge_home_review_candidates($1)")
            .bind(actor)
            .fetch_all(&app.db)
            .await
            .map_err(internal)?;
    let mut closed = Vec::new();
    let mut approved = Vec::new();
    for project in projects {
        let repo = Repo::authorized(app, actor.to_owned(), project, Permission::Read)?;
        let states = super::super::merge_requests::states(&app.db, &repo).await?;
        // An approval applies only to the reviewed source SHA. The existing status
        // reader also handles fork source refs and imported historical revisions.
        let votes: Vec<(Uuid, String, String, String)> = sqlx::query_as(
            "SELECT id,source_branch,target_branch,approved_sha
            FROM forge_home_review_candidates($1) WHERE project_id=$2 AND approved_sha IS NOT NULL",
        )
        .bind(actor)
        .bind(project)
        .fetch_all(&app.db)
        .await
        .map_err(internal)?;
        for (id, source, target, sha) in votes {
            if !states.contains_key(&id)
                && crate::reviews::status(&app.db, &repo, id, &source, &target)
                    .await?
                    .revisions
                    .is_some_and(|rev| rev.head == sha)
            {
                approved.push(id);
            }
        }
        closed.extend(states.into_keys());
    }
    sqlx::query_as(include_str!("home_reviews.sql"))
        .bind(actor)
        .bind(&closed)
        .bind(&approved)
        .bind(include_assigned)
        .bind(size)
        .fetch_all(&app.db)
        .await
        .map_err(internal)
}
