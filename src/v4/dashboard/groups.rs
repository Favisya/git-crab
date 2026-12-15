use crate::{
    App,
    access::{WebResult, identify_v4, internal, missing},
    web,
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query, State},
    http::HeaderMap,
    response::Response,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(super) struct List {
    tab: Option<String>,
    filter: Option<String>,
    sort: Option<String>,
    page: Option<u32>,
    parent_id: Option<i64>,
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(q): Query<List>,
) -> WebResult<Json<Value>> {
    let (explore, inactive) = match q.tab.as_deref().unwrap_or("member") {
        "member" => (false, false),
        "inactive" => (false, true),
        "explore-active" => (true, false),
        "explore-inactive" => (true, true),
        _ => return Err(super::super::bad_request("Unknown group tab")),
    };
    let actor = if explore {
        super::super::viewer(&app, &headers).await?
    } else {
        identify_v4(&app.db, &headers).await?
    };
    let order = match q.sort.as_deref().unwrap_or("created_desc") {
        "name_asc" => "lower(name) ASC,id",
        "name_desc" => "lower(name) DESC,id DESC",
        "updated_asc" => "updated_at ASC NULLS FIRST,id",
        "updated_desc" => "updated_at DESC NULLS LAST,id DESC",
        "created_asc" => "created_at ASC NULLS FIRST,id",
        "created_desc" => "created_at DESC NULLS LAST,id DESC",
        _ => return Err(super::super::bad_request("Invalid group sort")),
    };
    let page = q.page.unwrap_or(1);
    if page == 0 {
        return Err(super::super::bad_request("Invalid group page"));
    }
    let rows: Value = sqlx::query_scalar(&include_str!("groups.sql").replace("/* ORDER */", order))
        .bind(actor)
        .bind(explore)
        .bind(inactive)
        .bind(q.parent_id)
        .bind(q.filter.unwrap_or_default())
        .bind(i64::from(page - 1) * 20)
        .fetch_one(&app.db)
        .await
        .map_err(internal)?;
    Ok(Json(rows))
}

pub(super) async fn page(
    State(app): State<App>,
    headers: HeaderMap,
    Path(path): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    if let Some(group) = path.strip_suffix("/-/edit") {
        return super::super::groups::mfa::settings_page(&app, &headers, &uri, group).await;
    }
    let actor = super::super::viewer(&app, &headers).await?;
    if let Some((group, section)) = path.rsplit_once("/-/") {
        if section == "boards" || section.starts_with("boards/") {
            return super::super::boards::page(
                &app,
                &headers,
                group,
                super::super::boards::Parent::Group,
                section.strip_prefix("boards/"),
            )
            .await;
        }
        if matches!(
            section,
            "issues" | "work_items" | "labels" | "milestones" | "merge_requests"
        ) || section.starts_with("milestones/")
        {
            let mut conn = app.db.acquire().await.map_err(internal)?;
            super::super::groups::planning(&mut conn, &actor, group).await?;
            return Ok(web::render_page(
                &headers,
                if actor.is_empty() { "guest=1" } else { "" },
            ));
        }
        return Err(missing());
    }
    let access = super::super::groups::visible_access(&app.db, &actor, &path).await?;
    Ok(web::render_page(
        &headers,
        if actor.is_empty() {
            "guest=1"
        } else if access == 50 {
            "group-settings=1"
        } else {
            ""
        },
    ))
}
