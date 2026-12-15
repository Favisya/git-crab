use super::{
    Access, Filter, LookupScope, ProjectScope, Route, Scope, authorize_change, list_in, lookup,
    viewer,
};
use crate::{
    App,
    access::{WebResult, internal, missing},
};
use axum::{
    Router,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::Response,
    routing::get,
};
use serde::Deserialize;

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/dashboard/snippets", get(personal))
        .route("/explore/snippets", get(public))
        .route("/-/snippets/new", get(new_personal))
        .route("/-/snippets/{id}", get(show))
        .route("/-/snippets/{id}/edit", get(edit))
        .route("/{owner}/{project}/-/snippets", get(project))
        .route("/{owner}/{project}/-/snippets/new", get(new_project))
        .route("/{owner}/{project}/-/snippets/{id}", get(show))
        .route("/{owner}/{project}/-/snippets/{id}/edit", get(edit))
        .route("/api/ui/snippets", get(list))
}

fn render(headers: &HeaderMap, actor: &str, can_edit: bool) -> Response {
    let location = if actor.is_empty() {
        "guest=1"
    } else if can_edit {
        "editable-snippet=1"
    } else {
        ""
    };
    crate::web::render_page(headers, location)
}

fn login(app: &App, uri: &Uri) -> WebResult<Response> {
    Ok(crate::sessions::redirect_to_login(
        app,
        &uri.path().parse().map_err(internal)?,
    ))
}

async fn personal(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    let actor = viewer(&app, &headers).await?;
    if actor.is_empty() {
        return login(&app, &uri);
    }
    Ok(render(&headers, &actor, true))
}

async fn public(State(app): State<App>, headers: HeaderMap) -> WebResult<Response> {
    let actor = viewer(&app, &headers).await?;
    Ok(render(&headers, &actor, !actor.is_empty()))
}

async fn new_personal(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> WebResult<Response> {
    personal(State(app), headers, OriginalUri(uri)).await
}

async fn project(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, project)): Path<(String, String)>,
) -> WebResult<Response> {
    project_page(&app, &headers, &uri, &format!("{owner}/{project}"), false).await
}

async fn new_project(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, project)): Path<(String, String)>,
) -> WebResult<Response> {
    project_page(&app, &headers, &uri, &format!("{owner}/{project}"), true).await
}

async fn project_page(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    route: &str,
    create: bool,
) -> WebResult<Response> {
    let actor = viewer(app, headers).await?;
    if create && actor.is_empty() {
        return login(app, uri);
    }
    let mut db = app.db.acquire().await.map_err(internal)?;
    let result = ProjectScope::load(&mut db, &actor, Some(route)).await;
    let project = match result {
        Err(error)
            if actor.is_empty()
                && matches!(error.0, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) =>
        {
            return login(app, uri);
        }
        value => value?.ok_or_else(missing)?,
    };
    let can_create = project.level >= 20 && project.writable(&mut db).await.is_ok();
    if create && !can_create {
        return Err(missing());
    }
    Ok(render(headers, &actor, can_create))
}

async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(route): Path<Route>,
) -> WebResult<Response> {
    item_page(&app, &headers, &uri, route, false).await
}

async fn edit(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(route): Path<Route>,
) -> WebResult<Response> {
    item_page(&app, &headers, &uri, route, true).await
}

async fn item_page(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    route: Route,
    edit: bool,
) -> WebResult<Response> {
    let actor = viewer(app, headers).await?;
    let path = route.project_path();
    let scope = LookupScope::for_route(path.as_deref(), false);
    let access = if edit { Access::Edit } else { Access::Read };
    let (project, snippet) = match lookup(app, &actor, route.id, scope, access).await {
        Err(error)
            if actor.is_empty()
                && matches!(error.0, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) =>
        {
            return login(app, uri);
        }
        result => result?,
    };
    let writable = if let Some(project) = &project {
        let mut db = app.db.acquire().await.map_err(internal)?;
        crate::v4::lifecycle::is_writable(&mut db, project.id).await?
    } else {
        true
    };
    let allowed = |access| {
        writable && authorize_change(&snippet, &actor, project.as_ref(), access, false).is_ok()
    };
    let may_edit = allowed(Access::Edit);
    if edit && !may_edit {
        return Err(missing());
    }
    let location = if allowed(Access::Remove) {
        "editable-snippet=1&deletable-snippet=1"
    } else if may_edit {
        "editable-snippet=1"
    } else if actor.is_empty() {
        "guest=1"
    } else {
        ""
    };
    Ok(crate::web::render_page(headers, location))
}

#[derive(Deserialize)]
struct Listing {
    #[serde(flatten)]
    filter: Filter,
    project: Option<String>,
    public: bool,
}

async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<Listing>,
) -> WebResult<Response> {
    let actor = viewer(&app, &headers).await?;
    let scope = if query.project.is_some() {
        Scope::Project
    } else if query.public {
        Scope::Public
    } else if actor.is_empty() {
        return Err(crate::access::WebError(
            StatusCode::UNAUTHORIZED,
            "Authentication required",
        ));
    } else {
        Scope::Own
    };
    list_in(
        &app,
        &actor,
        &uri,
        query.filter,
        scope,
        query.project.as_deref(),
    )
    .await
}
