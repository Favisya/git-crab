//! The pinned CE list submits its selected global IDs as a comma-separated
//! string. Resolve the entire selection inside the project before any write.
use super::{check_origin, label_names, number};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    reviews,
    v4::{
        self, bad_request, input::NestedInput, lifecycle, merge_request_access, merge_requests,
        metadata::Kind, notifications,
    },
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(crate) struct LabelOptions {
    #[serde(default)]
    include_ancestor_groups: bool,
}

// The legacy CE multiselect uses title and numeric IDs, unlike the v4 labels API.
pub(crate) async fn labels(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, name)): Path<(String, String)>,
    Query(query): Query<LabelOptions>,
) -> WebResult<Json<Vec<Value>>> {
    let (project, repo) = v4::repository(&app, &headers, &format!("{owner}/{name}")).await?;
    if repo.permission < Permission::Write {
        return Err(missing());
    }
    sqlx::query_scalar(
        "SELECT jsonb_build_object('id',id,'title',name,'color',color)
         FROM project_labels WHERE NOT archived AND (project_id=$1 OR
            ($2 AND forge_project_in_group($1,group_id)))
         AND forge_merge_requests_available($1,$3) ORDER BY name,id",
    )
    .bind(project.id)
    .bind(query.include_ancestor_groups)
    .bind(repo.actor.as_str())
    .fetch_all(&app.db)
    .await
    .map(Json)
    .map_err(internal)
}

#[derive(Deserialize)]
pub(crate) struct Request {
    update: Selection,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Selection {
    issuable_ids: String,
    state_event: String,
    milestone_id: String,
    assignee_ids: Vec<String>,
    add_label_ids: Vec<i64>,
    remove_label_ids: Vec<i64>,
    subscription_event: String,
}

pub(crate) async fn update(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, name, _, _)): Path<(String, String, String, String)>,
    Json(Request { update }): Json<Request>,
) -> Result<StatusCode, merge_requests::EditError> {
    check_origin(&app, &headers)?;
    let path = format!("{owner}/{name}");
    let (project, repo) = v4::repository(&app, &headers, &path).await?;
    if repo.permission < Permission::Write {
        return Err(missing().into());
    }
    let ids = update
        .issuable_ids
        .split(',')
        .map(number)
        .collect::<Result<Vec<_>, _>>()?;
    if ids.len() > 100 {
        return Err(bad_request("Select at most 100 merge requests").into());
    }
    let mut db = app.db.acquire().await.map_err(internal)?;
    if !merge_request_access::existing_access(&mut db, project.id, &repo.actor).await? {
        return Err(missing().into());
    }
    lifecycle::writable(&mut db, project.id).await?;
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT r.iid,r.author FROM reviews r WHERE r.project_id=$1 AND r.api_id=ANY($2)
          AND NOT EXISTS(SELECT FROM gitlab_review_history WHERE review_id=r.id) ORDER BY r.iid",
    )
    .bind(project.id)
    .bind(&ids)
    .fetch_all(&mut *db)
    .await
    .map_err(internal)?;
    drop(db);
    if rows.len() != ids.len()
        || !update.state_event.is_empty()
            && rows
                .iter()
                .any(|(_, author)| !reviews::may_edit_as(&repo, author, false))
    {
        return Err(missing().into());
    }
    drop(repo);

    let subscription = match update.subscription_event.as_str() {
        "" => None,
        "subscribe" => Some(true),
        "unsubscribe" => Some(false),
        _ => return Err(bad_request("Invalid subscription").into()),
    };
    let mut fields = json!({});
    if !update.milestone_id.is_empty() {
        fields["milestone_id"] = json!(number(&update.milestone_id)?);
    }
    if let Some(selected) = update.assignee_ids.first() {
        fields["assignee_id"] = json!(number(selected)?);
    }
    for (field, labels) in [
        ("add_labels", update.add_label_ids),
        ("remove_labels", update.remove_label_ids),
    ] {
        if !labels.is_empty() {
            fields[field] = json!(label_names(&app, project.id, &labels).await?);
        }
    }
    // GitCrab's v4 API handles metadata and Git-backed state separately.
    // Reuse those operations and their permissions, notifications and hooks.
    let mut edits = Vec::new();
    if fields != json!({}) {
        edits.push(fields);
    }
    match update.state_event.as_str() {
        "close" | "reopen" => edits.push(json!({"state_event":update.state_event})),
        "" => {}
        _ => return Err(bad_request("Invalid merge request state").into()),
    }
    for (iid, _) in rows {
        for edit in &edits {
            let input = serde_json::from_value(edit.clone()).map_err(internal)?;
            let _ = merge_requests::edit(
                State(app.clone()),
                headers.clone(),
                Path((path.clone(), iid)),
                NestedInput(input),
            )
            .await?;
        }
        if let Some(subscribed) = subscription {
            let _ = notifications::change(
                State(app.clone()),
                headers.clone(),
                Path((path.clone(), iid)),
                Extension((Kind::Review, subscribed)),
            )
            .await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
