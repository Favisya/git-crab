mod overview;
use crate::{
    App,
    access::{WebResult, identify_v4, internal, missing},
    web,
};
use axum::{
    Json,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
pub(in crate::v4) use overview::legacy_group;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(super) struct List {
    tab: Option<String>,
    cursor: Option<u32>,
    active: Option<bool>,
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
        "id_desc" => "id DESC",
        "id_asc" => "id ASC",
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

// CE resolves the nested groups list locally in Apollo, using Rails JSON and
// the Link header. Reuse the same visibility and membership query as the API.
pub(super) async fn browser_list(
    State(app): State<App>,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
    Query(mut q): Query<List>,
) -> WebResult<Response> {
    let explore = uri.path() == "/explore/groups.json";
    let active = q.active.unwrap_or(true);
    q.tab = Some(
        match (explore, active) {
            (true, true) => "explore-active",
            (true, false) => "explore-inactive",
            (false, true) => "member",
            (false, false) => "inactive",
        }
        .to_owned(),
    );
    let page = q.cursor.unwrap_or(1);
    q.page = Some(page);
    let Json(result) = list(State(app), headers, Query(q)).await?;
    let items = result["items"]
        .as_array()
        .ok_or_else(|| internal("Invalid group list"))?;
    let rows=items.iter().map(|g|{
        let path=g["full_path"].as_str().unwrap_or_default();
        let url=format!("/groups/{path}");
        let owner=g["access_level"]==50;
        json!({
            "id":g["id"], "name":g["name"],"path":path.rsplit('/').next(),
            "full_name":g["full_name"],"full_path":path,"parent_id":g["parent_id"],
            "web_url":url,"edit_path":format!("{url}/-/edit"),
            "visibility":g["visibility"], "created_at":g["created_at"], "updated_at":g["updated_at"],
            "archived":g["archived"], "is_self_archived":g["self_archived"],
            "marked_for_deletion":g["pending_deletion"], "is_self_deletion_scheduled":g["marked"],
            "can_edit":owner, "can_archive":owner, "permission_integer":g["access_level"],
            "has_subgroups":g["children"],"subgroup_count":g["subgroup_count"],
            "group_members_count":g["direct_members"], "project_count":g["project_count"],
        })
    }).collect::<Vec<_>>();
    let mut links = Vec::new();
    if page > 1 {
        links.push(format!(
            "<{}?cursor={}>; rel=\"prev\"",
            uri.path(),
            page - 1
        ));
    }
    if u64::from(page) * 20 < result["total"].as_u64().unwrap_or_default() {
        links.push(format!(
            "<{}?cursor={}>; rel=\"next\"",
            uri.path(),
            page + 1
        ));
    }
    Ok((
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::LINK, &links.join(", ")),
        ],
        Json(rows),
    )
        .into_response())
}

// CE links to /:namespace from the sidebar and the directory.
pub(super) async fn namespace(
    State(app): State<App>,
    headers: HeaderMap,
    Path(path): Path<String>,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let actor = super::super::viewer(&app, &headers).await?;
    if let Some(page) =
        super::super::profiles::overview(&app, &actor, &path, &headers, &uri).await?
    {
        return Ok(page);
    }
    super::super::groups::visible_access(&app.db, &actor, &path).await?;
    let mut url = app.origin.clone();
    url.path_segments_mut()
        .map_err(|_| missing())?
        .clear()
        .extend(["groups", &path]);
    Ok(axum::response::Redirect::temporary(url.path()).into_response())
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
        if section == "children.json" {
            return overview::children(&app, &actor, group, &uri).await;
        }
        if matches!(section, "shared" | "shared_groups" | "inactive") {
            return overview::page(&app, &actor, group, &headers).await;
        }
        if matches!(
            section,
            "group_members" | "group_members/invite_search.json"
        ) {
            return super::super::members::group_page(&app, &headers, &uri, group).await;
        }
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
        if matches!(section.split('/').next(), Some("labels" | "milestones")) {
            return super::super::planning_pages::group_page(app, headers, &uri, group, section)
                .await;
        }
        if matches!(section, "issues" | "work_items") {
            let mut conn = app.db.acquire().await.map_err(internal)?;
            let ns = super::super::groups::planning(&mut conn, &actor, group).await?;
            let path = format!("/groups/{}/-/work_items", ns.full_path);
            if section == "issues" {
                let url = uri
                    .query()
                    .map_or_else(|| path.clone(), |q| format!("{path}?{q}"));
                return Ok(axum::response::Redirect::temporary(&url).into_response());
            }
            let lang = crate::sessions::page_locale(&headers);
            let heading = if lang == "ru" {
                "Рабочие элементы"
            } else {
                "Work items"
            };
            return Ok(axum::Extension(web::Content {
                title: format!("{heading} · {}", ns.name),
                body: format!(
                    r#"<div id="js-work-items" data-full-path="{}" data-router-path="{}"></div>"#,
                    web::escape(&ns.full_path),
                    web::escape(&path)
                ),
                assets: String::new(),
                guest: actor.is_empty(),
                lang,
            })
            .into_response());
        }
        if section == "merge_requests" {
            let mut conn = app.db.acquire().await.map_err(internal)?;
            let ns = super::super::groups::planning(&mut conn, &actor, group).await?;
            let (any, can_create):(bool,bool) = sqlx::query_as(
                "SELECT coalesce(bool_or(EXISTS(SELECT FROM reviews r WHERE r.project_id=p.id)),false),
                 coalesce(bool_or(p.role IN ('writer','maintainer','owner')),false)
                 FROM forge_readable_projects($1) p WHERE forge_project_in_group(p.id,$2)
                  AND forge_merge_requests_available(p.id,$1) AND forge_repository_code_readable(p.id,$1)",
            ).bind(&actor).bind(ns.id).fetch_one(&mut *conn).await.map_err(internal)?;
            let lang = crate::sessions::page_locale(&headers);
            let title = if lang == "ru" {
                "Запросы на слияние"
            } else {
                "Merge requests"
            };
            return Ok(axum::Extension(web::Content {
                title: format!("{title} · {}", ns.name),
                body: format!(
                    r#"<div class="js-merge-request-list-root" data-full-path="{}" data-namespace-id="{}"
 data-is-signed-in="{}" data-has-any-merge-requests="{any}" data-issuable-type="merge_request"
 data-autocomplete-award-emojis-path="/-/autocomplete/award_emojis"
 data-can-bulk-update="false" data-show-new-resource-dropdown="{can_create}"></div>"#,
                    web::escape(&ns.full_path),ns.id,!actor.is_empty()
                ),
                assets: r#"<link rel="stylesheet" href="/assets/page_bundles/issuable_list-2011c09d156c199953618a4f91d5e4977cbe0e55950809e0520ff63f69a4a658.css">"#.to_owned(),
                guest: actor.is_empty(),
                lang,
            }).into_response());
        }
        return Err(missing());
    }
    overview::page(&app, &actor, &path, &headers).await
}
