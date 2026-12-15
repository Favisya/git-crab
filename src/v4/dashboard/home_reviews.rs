use crate::{
    App,
    access::{Permission, WebResult, identify_v4, internal},
    repository::Repo,
};
use axum::{Json, extract::State, http::HeaderMap};
use serde_json::Value;
use uuid::Uuid;

pub(super) async fn list(State(app): State<App>, headers: HeaderMap) -> WebResult<Json<Value>> {
    let actor = identify_v4(&app.db, &headers).await?;
    let projects: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT project_id FROM forge_home_review_candidates($1)")
            .bind(&actor)
            .fetch_all(&app.db)
            .await
            .map_err(internal)?;
    let mut closed = Vec::new();
    let mut approved = Vec::new();
    for project in projects {
        let repo = Repo::authorized(&app, actor.clone(), project, Permission::Read)?;
        let states = super::super::merge_requests::states(&app.db, &repo).await?;
        // An approval applies only to the reviewed source SHA. The existing status
        // reader also handles fork source refs and imported historical revisions.
        let votes: Vec<(Uuid, String, String, String)> = sqlx::query_as(
            "SELECT id,source_branch,target_branch,approved_sha
            FROM forge_home_review_candidates($1) WHERE project_id=$2 AND approved_sha IS NOT NULL",
        )
        .bind(&actor)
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
    let body: Value = sqlx::query_scalar(include_str!("home_reviews.sql"))
        .bind(&actor)
        .bind(&closed)
        .bind(&approved)
        .fetch_one(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(body))
}
