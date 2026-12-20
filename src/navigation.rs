use crate::{
    App,
    access::{WebError, WebResult, identify, internal},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use std::collections::HashSet;

pub fn routes() -> Router<App> {
    Router::new()
        .route(
            "/api/project-navigation/wiki/{project}",
            get(crate::v4::integrations::wiki::navigation),
        )
        .route(
            "/api/project-navigation/markdown/{project}",
            post(crate::v4::integrations::tracker::preview)
                .layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route("/api/account/navigation/pins", get(show))
        .route(
            "/-/track_namespace_visits",
            post(track_namespace_visit).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/-/users/pins",
            put(update).layer(DefaultBodyLimit::max(100 * 1024 - 1)),
        )
}

#[derive(Deserialize)]
struct PanelQuery {
    panel: String,
}

#[derive(Deserialize)]
struct Pins {
    panel: String,
    menu_item_ids: Vec<String>,
}

#[derive(Deserialize)]
struct NamespaceVisit {
    #[serde(rename = "type")]
    kind: String,
    id: i64,
}

async fn track_namespace_visit(
    State(app): State<App>,
    headers: HeaderMap,
    Json(visit): Json<NamespaceVisit>,
) -> WebResult<StatusCode> {
    let actor = identify(&app.db, &headers).await?;
    if !matches!(visit.kind.as_str(), "projects" | "groups") || visit.id <= 0 {
        return Err(WebError(StatusCode::BAD_REQUEST, "Invalid namespace visit"));
    }
    let mut tx = app.db.begin().await.map_err(internal)?;
    sqlx::query("SELECT FROM accounts WHERE username=$1 FOR UPDATE")
        .bind(&actor)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    sqlx::query(
        "DELETE FROM navigation_namespace_visits WHERE username=$1
         AND visited_at <= now() - interval '3 months'",
    )
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    let insert = if visit.kind == "groups" {
        format!(
            "INSERT INTO navigation_namespace_visits(username,group_id,visited_at)
             SELECT $1,n.id,now() {} AND n.kind='group' AND n.id=$2 AND NOT EXISTS (
                 SELECT FROM navigation_namespace_visits v WHERE v.username=$1
                   AND v.project_id IS NULL AND v.group_id=n.id
                   AND v.visited_at >= now() - interval '15 minutes')",
            crate::v4::groups::VISIBLE_GROUPS
        )
    } else {
        "INSERT INTO navigation_namespace_visits(username,project_id,visited_at)
         SELECT $1,p.id,now() FROM forge_visible_projects($1) p
         WHERE p.api_id=$2 AND NOT EXISTS (
            SELECT FROM navigation_namespace_visits v WHERE v.username=$1
              AND v.project_id=p.id AND v.group_id IS NULL
              AND v.visited_at >= now() - interval '15 minutes')"
            .to_owned()
    };
    sqlx::query(&insert)
        .bind(actor)
        .bind(visit.id)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::OK)
}

fn defaults(panel: &str) -> WebResult<&'static [&'static str]> {
    match panel {
        "project" => Ok(&[
            "project_overview",
            "members",
            "project_issue_list",
            "branches",
            "project_merge_request_list",
            "pipelines",
        ]),
        "group" => Ok(&[
            "group_overview",
            "members",
            "group_issue_list",
            "issue_boards",
            "group_merge_request_list",
        ]),
        "organization" => Ok(&[]),
        _ => Err(WebError(
            StatusCode::BAD_REQUEST,
            "Invalid navigation panel",
        )),
    }
}

fn response(ids: Vec<String>) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(ids)).into_response()
}

async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<PanelQuery>,
) -> WebResult<Response> {
    let user = identify(&app.db, &headers).await?;
    Ok(response(
        read_current_pins(&app, &user, &query.panel).await?,
    ))
}

pub(crate) async fn read_current_pins(
    app: &App,
    user: &str,
    panel: &str,
) -> WebResult<Vec<String>> {
    let baseline = defaults(panel)?;
    let saved: Option<Vec<String>> =
        sqlx::query_scalar("SELECT item_ids FROM navigation_pins WHERE username=$1 AND panel=$2")
            .bind(user)
            .bind(panel)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?;
    Ok(saved.unwrap_or_else(|| baseline.iter().map(|v| v.to_string()).collect()))
}

async fn update(
    State(app): State<App>,
    headers: HeaderMap,
    input: Result<Json<Pins>, JsonRejection>,
) -> WebResult<Response> {
    let user = identify(&app.db, &headers).await?;
    let Json(pins) = input.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            WebError(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Navigation request is too large",
            )
        } else {
            WebError(StatusCode::BAD_REQUEST, "Invalid navigation pins")
        }
    })?;
    defaults(&pins.panel)?;
    if pins.menu_item_ids.iter().collect::<HashSet<_>>().len() != pins.menu_item_ids.len() {
        return Err(WebError(
            StatusCode::BAD_REQUEST,
            "Duplicate navigation item",
        ));
    }
    // Each panel is replaced as one row so simultaneous updates to another panel are independent.
    sqlx::query(
        "INSERT INTO navigation_pins (username, panel, item_ids) VALUES ($1, $2, $3)
        ON CONFLICT (username, panel) DO UPDATE SET item_ids = EXCLUDED.item_ids",
    )
    .bind(user)
    .bind(&pins.panel)
    .bind(&pins.menu_item_ids)
    .execute(&app.db)
    .await
    .map_err(internal)?;
    Ok(response(pins.menu_item_ids))
}
