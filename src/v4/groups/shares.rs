use super::{Pagination, issues};
use crate::{
    App,
    access::{Permission, WebResult, identify_v4},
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
