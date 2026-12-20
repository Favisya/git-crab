use super::{
    append_latest_query, assets, check_read, forwarded_query_pairs, latest_tag, visible_project,
};
use crate::{
    App,
    access::{Permission, WebError, WebResult, internal, missing},
    protection::tags::Policy,
    repository::Repo,
    sessions,
    v4::{Project, open_repository, query_token, web_repository::stock_shell},
    web::escape,
};
use axum::{
    Router,
    extract::{OriginalUri, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    middleware::from_fn,
    response::{IntoResponse, Response},
    routing::get,
};
use url::Url;

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/{owner}/{project}/-/releases", get(index))
        .route("/{owner}/{project}/-/releases/new", get(new))
        .route("/{owner}/{project}/-/releases/{tag}", get(show))
        .route(
            "/{owner}/{project}/-/releases/permalink/latest",
            get(latest),
        )
        .route(
            "/{owner}/{project}/-/releases/{tag}/downloads/{*file}",
            get(download),
        )
        .route(
            "/{owner}/{project}/-/releases/{tag}/{*remainder}",
            get(show_or_download_slash_tag),
        )
        .route(
            "/{owner}/{project}/-/releases/permalink/latest/downloads/{*file}",
            get(latest_download),
        )
        .layer(from_fn(query_token::extract))
}

pub(super) fn release_url(app: &App, project: &Project, tag: Option<&str>) -> WebResult<Url> {
    release_url_at(app, &format!("{}/{}", project.owner, project.name), tag)
}

pub(super) fn release_url_at(app: &App, project: &str, tag: Option<&str>) -> WebResult<Url> {
    let mut url = app.origin.clone();
    url.path_segments_mut()
        .map_err(|_| internal("invalid origin"))?
        .clear()
        .extend(project.split('/'))
        .extend(["-", "releases"])
        .extend(tag);
    Ok(url)
}

pub(super) fn download_url(app: &App, project: &Project, tag: &str, file: &str) -> WebResult<Url> {
    let mut target = release_url(app, project, Some(tag))?;
    target
        .path_segments_mut()
        .map_err(|_| internal("invalid origin"))?
        .push("downloads")
        .extend(file.trim_start_matches('/').split('/'));
    Ok(target)
}

fn redirect(target: &Url) -> Response {
    (
        StatusCode::FOUND,
        [
            (header::LOCATION, target.as_str()),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
    )
        .into_response()
}

fn browser_session(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value.as_bytes().starts_with(b"ForgeSession "))
}

pub(in crate::v4) fn login_or_error(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    error: WebError,
) -> WebResult<Response> {
    if (error.0 == StatusCode::NOT_FOUND
        && !headers.contains_key(header::AUTHORIZATION)
        && !headers.contains_key("private-token"))
        || (error.0 == StatusCode::UNAUTHORIZED && browser_session(headers))
    {
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(forwarded_query_pairs(uri))
            .finish();
        let mut path = uri.path().to_owned();
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query);
        }
        let uri = path.parse().map_err(internal)?;
        return Ok(sessions::redirect_to_login(app, &uri));
    }
    Err(error)
}

pub(in crate::v4) async fn release_repository(
    app: &App,
    headers: &HeaderMap,
    path: &str,
) -> WebResult<(Project, Repo)> {
    let (actor, project) = visible_project(app, headers, path).await?;
    if !project.code_visible() || !check_read(app, &project).await? {
        return Err(crate::v4::issues::forbidden());
    }
    open_repository(app, actor, project)
}

pub(in crate::v4) fn release_error(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    error: WebError,
) -> WebResult<Response> {
    if error.0 == StatusCode::FORBIDDEN {
        return Err(missing());
    }
    login_or_error(app, headers, uri, error)
}

async fn download(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name, tag, file)): Path<(String, String, String, String)>,
) -> WebResult<Response> {
    asset(
        &app,
        &headers,
        &uri,
        &format!("{owner}/{name}"),
        &tag,
        &file,
    )
    .await
}

async fn show_or_download_slash_tag(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name, first, remainder)): Path<(String, String, String, String)>,
) -> WebResult<Response> {
    if let Some((rest, file)) = remainder.rsplit_once("/downloads/") {
        let tag = format!("{first}/{rest}");
        return asset(&app, &headers, &uri, &format!("{owner}/{name}"), &tag, file).await;
    }
    let tag = format!("{first}/{remainder}");
    let action = if uri.path().ends_with("/edit") {
        Page::Form(tag.strip_suffix("/edit"))
    } else {
        Page::Tag(&tag)
    };
    page(&app, &headers, &uri, &owner, &name, action).await
}

async fn index(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name)): Path<(String, String)>,
) -> WebResult<Response> {
    page(&app, &headers, &uri, &owner, &name, Page::Index).await
}

async fn show(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name, tag)): Path<(String, String, String)>,
) -> WebResult<Response> {
    page(&app, &headers, &uri, &owner, &name, Page::Tag(&tag)).await
}

async fn new(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name)): Path<(String, String)>,
) -> WebResult<Response> {
    page(&app, &headers, &uri, &owner, &name, Page::Form(None)).await
}

async fn latest(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name)): Path<(String, String)>,
) -> WebResult<Response> {
    page(&app, &headers, &uri, &owner, &name, Page::Latest).await
}

#[derive(Clone, Copy)]
enum Page<'a> {
    Index,
    Tag(&'a str),
    Form(Option<&'a str>),
    Latest,
}

async fn page(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    owner: &str,
    name: &str,
    page: Page<'_>,
) -> WebResult<Response> {
    let anonymous = HeaderMap::new();
    let headers = if browser_session(headers) {
        headers
    } else {
        &anonymous
    };
    let (project, repo) = match release_repository(app, headers, &format!("{owner}/{name}")).await {
        Ok(repository) => repository,
        Err(error) => return release_error(app, headers, uri, error),
    };
    if repo
        .read(
            &[
                "for-each-ref",
                "--count=1",
                "--format=%(objectname)",
                "refs/heads",
                "refs/tags",
            ],
            128,
        )
        .await?
        .is_empty()
    {
        let target = app
            .origin
            .join(&format!("{}/{}", project.owner, project.name))
            .map_err(internal)?;
        return Ok((
            StatusCode::SEE_OTHER,
            [
                (header::LOCATION, target.as_str()),
                (header::CACHE_CONTROL, "private, no-store"),
            ],
        )
            .into_response());
    }
    let tag = match page {
        Page::Index | Page::Form(None) => None,
        Page::Tag(tag) | Page::Form(Some(tag)) => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM project_releases WHERE project_id=$1 AND tag_name=$2)",
            )
            .bind(project.id)
            .bind(tag)
            .fetch_one(&app.db)
            .await
            .map_err(internal)?;
            if !exists {
                return Err(missing());
            }
            Some(tag)
        }
        Page::Latest => {
            let tag = latest_tag(&app.db, project.id).await?;
            let mut target = release_url(app, &project, Some(&tag))?;
            append_latest_query(&mut target, uri);
            return Ok(redirect(&target));
        }
    };
    let editable = if repo.permission >= Permission::Write {
        let mut connection = app.db.acquire().await.map_err(internal)?;
        crate::v4::lifecycle::is_writable(&mut connection, project.id).await?
            && match tag {
                Some(tag) => Policy::load(&repo.path)
                    .map_err(internal)?
                    .can_create(tag.as_bytes(), repo.permission.level()),
                None => true,
            }
    } else {
        false
    };
    if matches!(page, Page::Form(_)) && !editable {
        return Err(missing());
    }
    if project.owner != owner {
        let mut target = release_url(app, &project, tag)?;
        if let Page::Form(tag) = page {
            target
                .path_segments_mut()
                .map_err(|_| internal("invalid origin"))?
                .push(if tag.is_some() { "edit" } else { "new" });
        }
        append_latest_query(&mut target, uri);
        return Ok(redirect(&target));
    }
    let path = escape(&format!("{}/{}", project.owner, project.name));
    let common = format!(
        r#"data-project-id="{}" data-project-path="{path}""#,
        project.api_id
    );
    let lang = sessions::page_locale(headers);
    let text = |en, ru| if lang == "ru" { ru } else { en };
    let (entry, title, body) = match page {
        Page::Index => {
            let new_path = if editable {
                format!(r#"data-new-release-path="/{path}/-/releases/new""#)
            } else {
                String::new()
            };
            let body = format!(
                include_str!("../../../web/releases/index.html"),
                common = common,
                new_path = new_path
            );
            ("index", text("Releases", "Релизы"), body)
        }
        Page::Tag(tag) => (
            "show",
            tag,
            format!(
                include_str!("../../../web/releases/show.html"),
                escape(tag),
                common = common
            ),
        ),
        Page::Form(tag) => {
            let (action, title, attributes) = match tag {
                Some(tag) => (
                    "edit",
                    text("Edit release", "Изменить релиз"),
                    format!(
                        r#"data-tag-name="{}" data-delete-release-docs-path="/help/user/project/releases/_index.md#delete-a-release""#,
                        escape(tag)
                    ),
                ),
                None => (
                    "new",
                    text("New release", "Новый релиз"),
                    format!(
                        r#"data-default-branch="{}""#,
                        escape(&project.default_branch)
                    ),
                ),
            };
            let mut list = release_url(app, &project, None)?;
            list.set_fragment(tag);
            let body = format!(
                include_str!("../../../web/releases/form.html"),
                action = action,
                common = common,
                attributes = attributes,
                path = path,
                back = escape(&list[url::Position::BeforePath..])
            );
            (action, title, body)
        }
        Page::Latest => unreachable!("permalink redirected above"),
    };
    let assets = format!(
        r#"<link rel="stylesheet" href="/assets/page_bundles/releases-dba028079ca6f9aecf4530b0c4a55f4ec03638ec0537e6fe8e68675a380d5934.css">{}"#,
        stock_shell::scripts(&[&format!("pages.projects.releases.{entry}")])
    );
    stock_shell::render(
        app,
        &project,
        &repo.actor,
        stock_shell::Page {
            lang,
            active: "releases",
            body: &body,
            assets: &assets,
            id: &format!("projects:releases:{entry}"),
            type_id: tag.unwrap_or_default(),
            title: &format!("{title} · {}", project.display_name),
            reference: None,
            globals: None,
        },
    )
    .await
}

async fn asset(
    app: &App,
    headers: &HeaderMap,
    uri: &Uri,
    path: &str,
    tag: &str,
    file: &str,
) -> WebResult<Response> {
    let (project, repo) = match release_repository(app, headers, path).await {
        Ok(repository) => repository,
        Err(error) => return release_error(app, headers, uri, error),
    };
    let target = assets::link_target(&app.db, project.id, tag, file).await?;
    let target = Url::parse(&target).map_err(internal)?;
    if !matches!(target.scheme(), "http" | "https" | "ftp") {
        return Err(missing());
    }
    if target.origin() == app.origin.origin() {
        return Ok(redirect(&target));
    }
    let body = format!(
        include_str!("redirect.html"),
        brand = crate::web::brand::current().name_html(),
        url = escape(target.as_str()),
    );
    // A download token grants access to the asset, not a browser session.
    let actor = if browser_session(headers) {
        &repo.actor
    } else {
        ""
    };
    let mut response = stock_shell::render(
        app,
        &project,
        actor,
        stock_shell::Page {
            lang: sessions::page_locale(headers),
            active: "releases",
            body: &body,
            assets: "",
            id: "projects:releases:downloads",
            type_id: tag,
            title: &project.display_name,
            reference: None,
            globals: None,
        },
    )
    .await?;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

async fn latest_download(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path((owner, name, file)): Path<(String, String, String)>,
) -> WebResult<Response> {
    let anonymous = HeaderMap::new();
    let headers = if browser_session(&headers) {
        &headers
    } else {
        &anonymous
    };
    let (project, _) = match release_repository(&app, headers, &format!("{owner}/{name}")).await {
        Ok(repository) => repository,
        Err(error) => return release_error(&app, headers, &uri, error),
    };
    if !assets::valid_path(&format!("/{file}")) {
        return Err(missing());
    }
    let tag = latest_tag(&app.db, project.id).await?;
    let mut target = download_url(&app, &project, &tag, &file)?;
    append_latest_query(&mut target, &uri);
    Ok(redirect(&target))
}
