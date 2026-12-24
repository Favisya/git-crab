use super::{Pagination, issues};
use crate::{
    App,
    access::{Permission, WebResult, identify_v4, internal},
    v4,
};
use axum::{
    Extension, Router,
    extract::{OriginalUri, Path, Query, State},
    http::HeaderMap,
    response::Response,
    routing::get,
};
use serde_json::Value;

#[derive(Clone, Copy)]
enum Scope {
    Group,
    Project,
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/projects/{id}/groups",
            get(list).layer(Extension(Collection::Ancestors)),
        )
        .route(
            "/groups/{group}/access_requests",
            get(requests).layer(Extension(Scope::Group)),
        )
        .route(
            "/projects/{id}/access_requests",
            get(requests).layer(Extension(Scope::Project)),
        )
}

async fn requests(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    Extension(scope): Extension<Scope>,
    Query(query): Query<Pagination>,
) -> WebResult<Response> {
    let actor = identify_v4(&app.db, &headers).await?;
    let mut tx = issues::snapshot(&app.db).await?;
    let allowed = match scope {
        Scope::Group => {
            super::lookup(&mut tx, &actor, &id, true)
                .await?
                .access_level
                >= 40
        }
        Scope::Project => {
            let project =
                v4::find_from_connection(&mut *tx, &actor, &id, v4::READABLE_PROJECTS).await?;
            Permission::from_role(&project.role)? >= Permission::Maintain
        }
    };
    if !allowed {
        return Err(issues::forbidden());
    }
    // GitCrab currently accepts memberships and invitations, but no pending access requests.
    query
        .validate()?
        .response(&app.origin, &uri, Vec::<Value>::new(), 0)
}

#[derive(Clone, Copy)]
enum Collection {
    Ancestors,
}

const ANCESTOR: &str =
    "EXISTS(SELECT FROM projects p JOIN namespaces home ON home.id=p.namespace_id
    WHERE p.api_id=$2 AND n.id=ANY(home.traversal_ids))";
const INVITED: &str =
    "EXISTS(SELECT FROM project_group_links l JOIN projects p ON p.id=l.project_id
    WHERE p.api_id=$2 AND l.group_id=n.id AND forge_membership_active(l.expires_at))";

async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(id): Path<String>,
    Extension(collection): Extension<Collection>,
    Query(query): Query<super::Filter>,
) -> WebResult<Response> {
    let actor = v4::viewer(&app, &headers).await?;
    let page = query.pagination.validate()?;
    let mut tx = issues::snapshot(&app.db).await?;
    let project = v4::find_from_connection(&mut *tx, &actor, &id, v4::VISIBLE_PROJECTS).await?;
    let scope = project.api_id;
    let relation = match collection {
        Collection::Ancestors if query.with_shared.unwrap_or(false) => {
            format!("{ANCESTOR} OR {INVITED}")
        }
        Collection::Ancestors => ANCESTOR.to_owned(),
    };
    let filter = format!(
        "{} AND n.kind='group' AND ({relation})
        AND ($3='' OR strpos(lower(n.name),lower($3))>0 OR strpos(lower(n.full_path),lower($3))>0)",
        super::VISIBLE_GROUPS
    );
    let search = query.search.as_deref().unwrap_or("");
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) {filter}"))
        .bind(&actor)
        .bind(scope)
        .bind(search)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    let rows: Vec<super::Namespace> = sqlx::query_as(&format!(
        "{} {filter} ORDER BY n.name,n.id LIMIT $4 OFFSET $5",
        super::SELECT
    ))
    .bind(&actor)
    .bind(scope)
    .bind(search)
    .bind(i64::from(page.size))
    .bind(page.offset() as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let items = rows.iter().map(|n| n.json(&app)).collect();
    page.response(&app.origin, &uri, items, total as u64)
}
