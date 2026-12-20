//! Dashboard::Activity and the event partial consumed by the CE homepage.
use crate::{
    App,
    access::{WebResult, identify_v4, internal, missing},
    v4::{bad_request, web_repository::stock_shell::with_path},
    web::escape,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, Uri, header},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FILTERS: &[(&str, &str, &str)] = &[
    ("all", "All", "Все"),
    ("push", "Push events", "Отправка изменений"),
    ("merged", "Merge events", "Слияния"),
    ("issue", "Issue events", "Задачи"),
    ("comments", "Comments", "Комментарии"),
    ("wiki", "Wiki", "Вики"),
    ("designs", "Designs", "Дизайны"),
    ("team", "Team", "Команда"),
];

fn event_filter(headers: &HeaderMap) -> &'static str {
    let choice = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|cookies| {
            cookies
                .split(';')
                .find_map(|s| s.trim().strip_prefix("event_filter="))
        });
    FILTERS
        .iter()
        .find(|f| Some(f.0) == choice)
        .map_or("all", |f| f.0)
}

pub(in crate::v4) fn page(headers: &HeaderMap, uri: &Uri, lang: &str) -> String {
    let active = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .find(|(k, _)| k == "filter")
        .map(|(_, v)| v)
        .unwrap_or_default();
    let mut tabs = String::new();
    for (name, en, ru) in [
        ("", "Your activity", "Ваша активность"),
        ("projects", "Your projects", "Ваши проекты"),
        ("starred", "Starred projects", "Избранные проекты"),
        ("followed", "Followed users", "Подписки"),
    ] {
        let href = if name.is_empty() {
            String::new()
        } else {
            format!("?filter={name}")
        };
        let class = if active == name {
            " active gl-tab-nav-item-active"
        } else {
            ""
        };
        let label = if lang == "ru" { ru } else { en };
        tabs.push_str(&format!(r#"<li role="presentation" class="nav-item"><a role="tab" class="nav-link gl-tab-nav-item{class}" href="/dashboard/activity{href}">{label}</a></li>"#));
    }
    let choice = event_filter(headers);
    let mut filters = String::new();
    for &(key, en, ru) in FILTERS {
        let class = if key == choice {
            r#" class="active""#
        } else {
            ""
        };
        let label = if lang == "ru" { ru } else { en };
        filters.push_str(&format!(r#"<li{class}><a class="event-filter-link" id="{key}_event_filter" title="Filter by {}" href="/dashboard/activity"><span> {label}</span></a></li>"#,en.to_ascii_lowercase()));
    }
    include_str!("../../../web/dashboard/activity.html")
        .replace(
            "@TITLE@",
            if lang == "ru" {
                "Активность"
            } else {
                "Activity"
            },
        )
        .replace("@TABS@", &tabs)
        .replace("@FILTERS@", &filters)
}

#[derive(Deserialize)]
pub(super) struct Params {
    filter: Option<String>,
    page: Option<u32>,
    offset: Option<u32>,
    limit: Option<u32>,
}

#[derive(Serialize, sqlx::FromRow)]
pub(super) struct Event {
    project_number: i64,
    path: String,
    actor: String,
    created_at: DateTime<Utc>,
    action: String,
    title: String,
    item_path: Option<String>,
    sequence: i64,
    #[serde(skip)]
    kind: String,
    #[serde(skip)]
    actor_id: i64,
    #[serde(skip)]
    author: String,
    #[serde(skip)]
    project_name: String,
    #[serde(skip)]
    namespace: String,
}

async fn events(app: &App, actor: &str, q: Params, kind: &str) -> WebResult<Vec<Event>> {
    let filter = match q.filter.as_deref().unwrap_or("your_activity") {
        "projects" | "your_projects" => "your_projects",
        "your_activity" => "your_activity",
        "starred" => "starred",
        "followed" => "followed",
        _ => return Err(bad_request("Invalid activity query")),
    };
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let page = q
        .page
        .unwrap_or(1)
        .checked_sub(1)
        .ok_or_else(|| bad_request("Invalid activity query"))?;
    let offset = q
        .offset
        .map_or(i64::from(page) * i64::from(limit), i64::from);
    sqlx::query_as(include_str!("activity.sql"))
        .bind(actor)
        .bind(filter)
        .bind(offset)
        .bind(kind)
        .bind(i64::from(limit))
        .fetch_all(&app.db)
        .await
        .map_err(internal)
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(q): Query<Params>,
) -> WebResult<Json<Vec<Event>>> {
    let actor = identify_v4(&app.db, &headers).await?;
    events(&app, &actor, q, "all").await.map(Json)
}

pub(super) async fn personal(
    State(app): State<App>,
    headers: HeaderMap,
    Path(username): Path<String>,
    Query(mut q): Query<Params>,
) -> WebResult<Json<Value>> {
    let actor = identify_v4(&app.db, &headers).await?;
    if actor != username {
        return Err(missing());
    }
    q.filter = None;
    render(&app, events(&app, &actor, q, "all").await?, true)
}

pub(super) async fn feed(app: &App, headers: &HeaderMap, q: Params) -> WebResult<Json<Value>> {
    let actor = identify_v4(&app.db, headers).await?;
    let first = q.offset.unwrap_or_default() == 0;
    let rows = events(app, &actor, q, event_filter(headers)).await?;
    if first && rows.is_empty() {
        let html = include_str!("../../../web/dashboard/empty_activity.html");
        return Ok(Json(json!({"html":html,"count":0})));
    }
    render(app, rows, false)
}

fn render(app: &App, rows: Vec<Event>, personal: bool) -> WebResult<Json<Value>> {
    let mut html = String::new();
    for row in &rows {
        html.push_str(&row.partial(app, personal)?);
    }
    Ok(Json(json!({"html":html,"count":rows.len()})))
}

impl Event {
    // app/views/events/_event.html.haml with the same project and user variants.
    fn partial(&self, app: &App, personal: bool) -> WebResult<String> {
        const SPRITE: &str =
            "/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg";
        let time = self.created_at.format("%Y-%m-%dT%H:%M:%SZ");
        let timestamp = self.created_at.format("%b %-d, %Y %-I:%M%P");
        let day = self.created_at.format("%b %-d, %Y");
        let (kind, icon) = match self.kind.as_str() {
            "issue" => ("opened", "status_open"),
            "comments" => ("commented", "comment"),
            "merged" if self.action.starts_with("accepted") => ("merged", "merge-request"),
            "merged" => ("opened", "merge-request"),
            _ => ("pushed", "commit"),
        };
        let svg = format!(
            r#"<svg class="s14" data-testid="{icon}-icon"><use href="{SPRITE}#{icon}"></use></svg>"#
        );
        let (class, user, inline, style) = if personal {
            let symbol = format!(
                r#"<div class="system-note-image {kind}-icon gl-rounded-full gl-bg-strong gl-leading-0">{svg}</div>"#
            );
            (
                "user-profile-activity !gl-pl-7",
                symbol,
                String::new(),
                " gl-font-semibold gl-text-default",
            )
        } else {
            let actor = escape(&self.actor);
            let name = escape(&self.author);
            let id = self.actor_id;
            let user = format!(
                r#"<div class="system-note-image user-avatar"><a href="/{actor}"><img alt="{name}&#39;s avatar" src="/api/v4/users/{id}/avatar" data-container="body" class="avatar s32 gl-inline-block has-tooltip" title="{name}"></a></div>
<div class="event-user-info"><span class="author-name"><a title="{name}" data-user-id="{id}" data-username="{actor}" class="js-user-link" href="/{actor}">{name}</a></span>&nbsp;<span class="username">@{actor}</span></div>"#
            );
            let inline = format!(
                r#"<span class="system-note-image-inline gl-flex gl-mr-2 gl-mt-1 {kind}-icon">{svg}</span>"#
            );
            ("project-activity-item", user, inline, "")
        };
        let path = escape(&self.path);
        let target = if let Some(suffix) = &self.item_path {
            let (reference, title) = self.title.split_once(' ').unwrap_or_default();
            let title = escape(title);
            format!(
                r#"<a class="event-target-link" title="{title}" href="/{path}{}">{}</a><span class="event-target-title gl-text-ellipsis gl-overflow-hidden" dir="auto"> &quot;{title}&quot;</span>"#,
                escape(suffix),
                escape(reference)
            )
        } else {
            let url = with_path(
                &app.origin,
                self.path.split('/').chain(["-", "commits", &self.title]),
            )?;
            format!(
                r#"<span><a class="ref-name" href="{}">{}</a></span>"#,
                escape(url.path()),
                escape(&self.title)
            )
        };
        let namespace = escape(&self.namespace);
        let project = escape(&self.project_name);
        let action = escape(&self.action);
        Ok(format!(
            r#"<li class="event-item gl-border-b-0 gl-pb-3 gl-list-none {class}">
<div class="event-item-timestamp gl-text-sm"><time class="js-timeago" title="{timestamp}" datetime="{time}" tabindex="0" aria-label="{timestamp}" data-toggle="tooltip" data-placement="top" data-container="body">{day}</time></div>
{user}
<div class="event-title gl-flex">{inline}
<div class="event-title-block gl-inline-block gl-mr-2">
<span class="event-type {kind}{style}">{action}</span>
{target}
<span class="event-scope">at <a title="{project}" class="gl-link" href="/{path}"><span class="namespace-name">{namespace} / </span><span class="project-name">{project}</span></a></span>
</div></div></li>"#
        ))
    }
}
