//! GitLab FOSS 19.6.2 project and group labels and milestones. The HTML in web/planning
//! adapts the CE Haml views. Their original entry points handle listboxes,
//! color pickers, date pickers, Markdown, tabs and confirmation dialogs.
mod group;
pub(in crate::v4) use group::{group_page, group_write};
mod label;
mod milestone;

use super::{
    Pagination, bad_request, group_planning::Scope, groups, issues, viewer,
    web_repository::stock_shell,
};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    sessions::page_locale,
    v4::web_repository::stock_shell::scripts,
    web::{escape, stock_settings::SPRITE},
};
use axum::{
    Form, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/{owner}/{project}/-/labels",
            get(label::index).post(label::save),
        )
        .route("/{owner}/{project}/-/labels/new", get(label::form))
        .route(
            "/{owner}/{project}/-/labels/set_priorities",
            post(label::prioritize),
        )
        .route(
            "/{owner}/{project}/-/labels/{item}/remove_priority",
            delete(label::deprioritize),
        )
        .route("/{owner}/{project}/-/labels/{item}/edit", get(label::form))
        .route(
            "/{owner}/{project}/-/labels/{item}",
            post(label::save).delete(label::remove),
        )
        .route(
            "/{owner}/{project}/-/milestones",
            get(milestone::index).post(milestone::save),
        )
        .route("/{owner}/{project}/-/milestones/new", get(milestone::form))
        .route(
            "/{owner}/{project}/-/milestones/{item}",
            get(milestone::show)
                .post(milestone::save)
                .put(milestone::transition)
                .delete(milestone::remove),
        )
        .route(
            "/{owner}/{project}/-/milestones/{item}/edit",
            get(milestone::form),
        )
        .route(
            "/{owner}/{project}/-/milestones/{item}/{tab}",
            get(milestone::tab),
        )
}

// Older GitCrab bookmarks used the database ID. CE routes use the project IID.
pub(crate) async fn legacy(
    app: &App,
    headers: &HeaderMap,
    owner: &str,
    name: &str,
    id: Option<i64>,
) -> WebResult<Response> {
    let path = format!("{owner}/{name}");
    let mut target = format!("/{path}/-/milestones");
    if let Some(id) = id {
        let ctx =
            issues::Context::issue_reader_for(app, viewer(app, headers).await?, &path).await?;
        let iid: i64 =
            sqlx::query_scalar("SELECT iid FROM project_milestones WHERE project_id=$1 AND id=$2")
                .bind(ctx.project.id)
                .bind(id)
                .fetch_optional(&app.db)
                .await
                .map_err(internal)?
                .ok_or_else(missing)?;
        target.push_str(&format!("/{iid}"));
    }
    Ok(Redirect::temporary(&target).into_response())
}

#[derive(Deserialize)]
struct Route {
    #[serde(skip)]
    group: bool,
    owner: String,
    project: String,
    item: Option<String>,
    tab: Option<String>,
}

impl Route {
    fn path(&self) -> String {
        format!("{}/{}", self.owner, self.project)
    }
    fn id(&self) -> WebResult<i64> {
        self.item
            .as_deref()
            .and_then(|v| v.parse().ok())
            .filter(|n| *n > 0)
            .ok_or_else(missing)
    }

    async fn read(&self, app: &App, headers: &HeaderMap) -> WebResult<Context> {
        if self.group {
            let actor = viewer(app, headers).await?;
            let mut conn = app.db.acquire().await.map_err(internal)?;
            let group = groups::planning(&mut conn, &actor, &self.project).await?;
            return Ok(Context::Group(Box::new(group), actor));
        }
        Ok(Context::Project(Box::new(
            self.read_project(app, headers).await?,
        )))
    }
    async fn read_project(&self, app: &App, headers: &HeaderMap) -> WebResult<issues::Context> {
        let ctx = issues::Context::issue_reader_for(app, viewer(app, headers).await?, &self.path())
            .await?;
        if !issues::available(&app.db, ctx.project.id, &ctx.actor).await? {
            return Err(missing());
        }
        Ok(ctx)
    }
}

enum Context {
    Project(Box<issues::Context>),
    Group(Box<groups::Namespace>, String),
}

impl Context {
    fn scope(&self) -> Scope {
        match self {
            Self::Project(ctx) => Scope::Project(ctx.project.id),
            Self::Group(group, _) => Scope::Group(group.id),
        }
    }

    fn actor(&self) -> &str {
        match self {
            Self::Project(ctx) => &ctx.actor,
            Self::Group(_, actor) => actor,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Project(ctx) => &ctx.project.display_name,
            Self::Group(group, _) => &group.name,
        }
    }

    fn permits(&self, permission: Permission) -> bool {
        let minimum = i32::from(permission.level());
        match self {
            Self::Project(ctx) => ctx
                .project
                .direct_level
                .max(ctx.project.group_level)
                .is_some_and(|level| level >= minimum),
            Self::Group(group, _) => !group.archived && group.access_level >= minimum,
        }
    }
}

const PATCH: &str = r#"<input type="hidden" name="_method" value="patch" autocomplete="off">"#;
const LABELS: &str = r#"<link rel="stylesheet" href="/assets/page_bundles/labels-b0b5ba3e5f6e1a541667c57dea134c151fd0ff3823e3218246f5147a12654fbf.css">"#;
const MILESTONE: &str = r#"<link rel="stylesheet" href="/assets/page_bundles/milestone-3b0877128cee050c3d00f48d7e7a97fff5d46fb210cace74a64e04e4db41ef2f.css">"#;
const ISSUABLE: &str = r#"<link rel="stylesheet" href="/assets/page_bundles/issuable-c567ade67730ef2ddd55f48caa85219505c112279db452c78b33836a61a0a30f.css">"#;

async fn render(
    app: &App,
    headers: &HeaderMap,
    ctx: &Context,
    page: &str,
    title: &str,
    body: &str,
) -> WebResult<Response> {
    let active = if page.starts_with("labels:") {
        "labels"
    } else {
        "milestones"
    };
    let mut assets = match page {
        "milestones:index" => MILESTONE.to_owned(),
        "milestones:show" => format!("{MILESTONE}{ISSUABLE}"),
        _ if active == "labels" => LABELS.to_owned(),
        _ => String::new(),
    };
    let Context::Project(ctx) = ctx else {
        return Ok(axum::Extension(crate::web::Content {
            title: title.to_owned(),
            body: body.to_owned(),
            assets,
            guest: ctx.actor().is_empty(),
            lang: page_locale(headers),
        })
        .into_response());
    };
    assets.push_str(&scripts(&[&format!(
        "pages.projects.{}",
        page.replace(':', ".")
    )]));
    stock_shell::render(
        app,
        &ctx.project,
        &ctx.actor,
        stock_shell::Page {
            lang: page_locale(headers),
            active,
            body,
            assets: &assets,
            id: &format!("projects:{page}"),
            type_id: "",
            title: &format!("{title} · {}", ctx.project.display_name),
            reference: None,
            globals: None,
        },
    )
    .await
}

fn tab_class(current: bool) -> &'static str {
    if current {
        " active gl-tab-nav-item-active"
    } else {
        ""
    }
}

fn project_name(ctx: &Context) -> String {
    match ctx {
        Context::Project(ctx) => escape(&format!(
            "{} / {}",
            ctx.project.namespace_full_name, ctx.project.display_name
        )),
        Context::Group(group, _) => escape(&group.full_name),
    }
}

fn encoded(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

#[derive(Default, Deserialize)]
struct Filters {
    #[serde(flatten)]
    paging: Pagination,
    #[serde(default, alias = "search_title")]
    search: String,
    #[serde(default)]
    archived: bool,
    state: Option<String>,
    sort: Option<String>,
}

impl Filters {
    fn query(&self) -> String {
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if !self.search.is_empty() {
            query.append_pair("search", &self.search);
        }
        if self.archived {
            query.append_pair("archived", "true");
        }
        if let Some(state) = &self.state {
            query.append_pair("state", state);
        }
        query.finish()
    }

    fn sort_options(&self, choices: &[(&str, &str, &str)]) -> String {
        let query = self.query();
        let data = choices
            .iter()
            .map(|(value, text, _)| {
                json!({
                    "text":text,"value":value,"href":format!("?sort={value}&{query}")
                })
            })
            .collect::<Vec<_>>();
        escape(&json!(data).to_string())
    }

    fn pagination(&self, page: &super::Page, total: i64) -> String {
        let mut links = String::new();
        let mut add = |number: u64, text: &str| {
            let query = escape(&self.query());
            let sort = encoded(self.sort.as_deref().unwrap_or_default());
            links.push_str(&format!(r#"<li class="page-item"><a class="page-link" href="?page={number}&amp;per_page={}&amp;sort={sort}&amp;{query}">{text}</a></li>"#,page.size));
        };
        if page.number > 1 {
            add(u64::from(page.number - 1), "Previous");
        }
        if page.offset() + u64::from(page.size) < total as u64 {
            add(u64::from(page.number) + 1, "Next");
        }
        if links.is_empty() {
            return links;
        }
        format!(
            r#"<nav aria-label="Pagination"><ul class="gl-pagination pagination">{links}</ul></nav>"#
        )
    }
}
