//! CE users/show. Keep the profile subject separate from the requesting actor:
//! every project, contribution, and calendar entry is scoped to the viewer.
use super::{PUBLIC_EMAIL, Profile};
use crate::{
    App,
    access::{WebResult, internal, missing},
    v4::{bad_request, dashboard::activity, user_status, viewer, web_repository::stock_shell},
    web::{Content, escape},
};
use axum::{
    Router,
    extract::{OriginalUri, Path, Query, State},
    http::{HeaderMap, Uri},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::types::Json as SqlJson;

const STYLES: &str = r#"<link rel="stylesheet" href="/assets/page_bundles/profile-b481488e88a128222d9619030430a07f04406d71ccd8a36d3984d0feafb2e584.css">
<link rel="stylesheet" href="/assets/page_bundles/projects-e92cc37bd5ca9eb9e6aba38cff827c4af6b78a0160510ae2416cd83acf9a2da7.css">"#;
const SECTIONS: &[&str] = &[
    "activity",
    "projects",
    "starred",
    "calendar.json",
    "calendar_activities",
];

pub(in crate::v4) fn routes() -> Router<App> {
    let mut routes = Router::new();
    for section in SECTIONS {
        routes = routes.route(&format!("/users/{{username}}/{section}"), get(section_page));
    }
    routes
}

pub(in crate::v4) fn is_page(path: &str) -> bool {
    path.strip_prefix("/users/")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(username, section)| !username.is_empty() && SECTIONS.contains(&section))
}

pub(in crate::v4) async fn redirect(app: &App, actor: &str, id: &str) -> WebResult<Response> {
    let username = if id == "me" {
        actor.to_owned()
    } else {
        let number = id.parse::<i64>().map_err(|_| missing())?;
        sqlx::query_scalar("SELECT username FROM accounts WHERE api_id=$1")
            .bind(number)
            .fetch_optional(&app.db)
            .await
            .map_err(internal)?
            .ok_or_else(missing)?
    };
    let url = stock_shell::with_path(&app.origin, [username.as_str()])?;
    Ok(Redirect::temporary(url.path()).into_response())
}

#[derive(sqlx::FromRow)]
struct User {
    id: i64,
    username: String,
    name: String,
    created_at: DateTime<Utc>,
    blocked: bool,
    public_email: Option<String>,
    profile_details: SqlJson<Profile>,
}
impl User {
    async fn lookup(app: &App, username: &str) -> WebResult<Option<Self>> {
        sqlx::query_as(&format!("SELECT api_id AS id,username,coalesce(display_name, username) AS name,
            created_at,blocked,{PUBLIC_EMAIL} AS public_email,coalesce(profile_details,'{{}}'::jsonb) AS profile_details
            FROM accounts u WHERE username=$1")).bind(username).fetch_optional(&app.db).await.map_err(internal)
    }
    fn visible(&self, actor: &str) -> bool {
        !self.blocked
            && (actor == self.username || self.profile_details.private_profile != Some(true))
    }
}

pub(in crate::v4) async fn overview(
    app: &App,
    actor: &str,
    username: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> WebResult<Option<Response>> {
    let Some(user) = User::lookup(app, username).await? else {
        return Ok(None);
    };
    user.page(app, actor, headers, uri, "overview")
        .await
        .map(Some)
}

#[derive(Deserialize)]
struct Filters {
    date: Option<String>,
    is_personal_homepage: Option<u8>,
    card_mode: Option<bool>,
    page: Option<u32>,
}

async fn section_page(
    State(app): State<App>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(username): Path<String>,
    Query(query): Query<Filters>,
) -> WebResult<Response> {
    let actor = viewer(&app, &headers).await?;
    let user = User::lookup(&app, &username).await?.ok_or_else(missing)?;
    if !user.visible(&actor) {
        return Err(missing());
    }
    let section = uri.path().rsplit('/').next().ok_or_else(missing)?;
    let homepage = query.is_personal_homepage == Some(1);
    if homepage && actor != username {
        return Err(missing());
    }
    let xhr = headers
        .get("x-requested-with")
        .is_some_and(|value| value == "XMLHttpRequest");
    match section {
        "calendar.json" => Ok(activity::calendar(&app, &actor, &username)
            .await?
            .into_response()),
        "calendar_activities" => {
            let date = query
                .date
                .and_then(|date| NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok())
                .ok_or_else(|| bad_request("Invalid date"))?;
            Ok(Html(activity::daily(&app, &actor, &username, date).await?).into_response())
        }
        "activity" if xhr || homepage => {
            let params = Query::try_from_uri(&uri)
                .map_err(|_| bad_request("Invalid activity query"))?
                .0;
            Ok(
                activity::personal(&app, &actor, &username, params, homepage)
                    .await?
                    .into_response(),
            )
        }
        "projects" | "starred" if xhr => {
            let cards = query.card_mode.unwrap_or(false);
            let page = query.page.unwrap_or(1);
            Ok(
                super::projects::list(&app, &actor, &username, section, cards, page)
                    .await?
                    .into_response(),
            )
        }
        _ => user.page(&app, &actor, &headers, &uri, section).await,
    }
}

pub(in crate::v4) struct Navigation {
    pub(in crate::v4) path: String,
    pub(in crate::v4) menu: Vec<Value>,
    pub(in crate::v4) actions: String,
}

impl User {
    async fn page(
        &self,
        app: &App,
        actor: &str,
        headers: &HeaderMap,
        uri: &Uri,
        action: &str,
    ) -> WebResult<Response> {
        let lang = crate::sessions::page_locale(headers);
        let text = |en, ru| if lang == "ru" { ru } else { en };
        let username = escape(&self.username);
        let path = format!("/{username}");
        let mut menu = vec![
            json!({"id":"overview_menu","title":self.name,"avatar_shape":"circle","entity_id":self.id,"link":path,"is_active":action=="overview","items":[],"avatar":format!("/api/v4/users/{}/avatar",self.id)}),
        ];
        let tabs = if self.visible(actor) {
            for (name, key, title, icon) in [
                (
                    "activity",
                    "activity_menu",
                    text("Activity", "Активность"),
                    "history",
                ),
                (
                    "projects",
                    "personal_projects_menu",
                    text("Personal projects", "Личные проекты"),
                    "project",
                ),
                (
                    "starred",
                    "starred_projects_menu",
                    text("Starred projects", "Избранные проекты"),
                    "star-o",
                ),
            ] {
                menu.push(json!({"id":key,"title":title,"link":format!("/users/{username}/{name}"),"icon":icon,"is_active":action==name,"items":[]}));
            }
            match action {
                "overview" => {
                    let has_projects: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT FROM forge_visible_projects($1) WHERE owner=$2)",
                    )
                    .bind(actor)
                    .bind(&self.username)
                    .fetch_one(&app.db)
                    .await
                    .map_err(internal)?;
                    let projects = if has_projects {
                        format!(
                            include_str!("../../../web/profile/personal_projects.html"),
                            username = username
                        )
                    } else {
                        String::new()
                    };
                    format!(
                        include_str!("../../../web/profile/overview.html"),
                        username = username,
                        projects = projects
                    )
                }
                "activity" => format!(
                    include_str!("../../../web/profile/activity.html"),
                    username = username
                ),
                "projects" | "starred" => format!(
                    include_str!("../../../web/profile/projects.html"),
                    username = username,
                    action = action
                ),
                _ => return Err(missing()),
            }
        } else {
            let (image, title) = if self.blocked {
                (
                    "empty-access-md-4ffd05f4c8b1559b122e14dd44f36d4a12670f4791051228d7687c2badb134d4.svg",
                    "This user is blocked",
                )
            } else {
                (
                    "empty-private-md-0626c6b1369c6699496f076a93ffdf53a741bb31632951a7d16996565c218c43.svg",
                    "This user has a private profile",
                )
            };
            format!(
                r#"<section class="gl-flex gl-empty-state gl-text-center gl-flex-col">
<div class="gl-max-w-full"><img alt="" class="gl-dark-invert-keep-hue" src="/assets/illustrations/empty-state/{image}"></div>
<div class="gl-empty-state-content gl-mx-auto gl-my-0 gl-m-auto gl-p-5"><h1 class="gl-text-size-h-display gl-leading-36 gl-mt-0 gl-mb-0 h4">{title}</h1></div></section>"#
            )
        };
        let actions = if actor == self.username {
            format!(
                r#"<div class="cover-controls gl-flex gl-items-center gl-gap-3"><a title="Edit profile" class="gl-button btn btn-sm btn-default btn-default-tertiary" href="/-/user_settings/profile"><span class="gl-button-text">{}</span></a></div>"#,
                text("Edit", "Изменить")
            )
        } else {
            String::new()
        };
        let mut status = String::new();
        let mut busy = "";
        if !self.blocked {
            let current = user_status::read(app, &self.username).await?;
            if current["availability"] == "busy" {
                busy = r#"<span class="gl-badge badge badge-pill badge-warning gl-absolute gl-flex gl-justify-center gl-items-center gl-left-1/2 gl-border gl-border-white -gl-translate-x-1/2 gl-top-full -gl-mt-3"><span class="gl-badge-content">Busy</span></span>"#;
            }
            if let Some(emoji) = current["emoji"].as_str() {
                let icon = user_status::render_message(&format!(":{emoji}:"));
                let message = current["message_html"].as_str().unwrap_or_default();
                status = format!(
                    include_str!("../../../web/profile/status.html"),
                    icon = icon,
                    message = message
                );
            }
        }
        let align = if status.is_empty() {
            "gl-justify-center"
        } else {
            "gl-justify-start"
        };
        let pronouns = self
            .profile_details
            .pronouns
            .as_deref()
            .filter(|s| !s.is_empty() && !self.blocked)
            .map(|s| {
                format!(
                    r#"<span class="gl-text-md gl-text-subtle gl-font-normal"> ({})</span>"#,
                    escape(s)
                )
            })
            .unwrap_or_default();
        let sidebar = if self.blocked {
            String::new()
        } else {
            self.sidebar(actor)
        };
        let body = format!(
            include_str!("../../../web/profile/show.html"),
            avatar = format_args!("/api/v4/users/{}/avatar", self.id),
            busy = busy,
            align = align,
            name = escape(&self.name),
            pronouns = pronouns,
            username = username,
            status = status,
            sidebar_class = if self.blocked {
                ""
            } else {
                " gl-detail-layout-container-has-sidebar"
            },
            sidebar = sidebar,
            tabs = tabs
        );
        let content = Content {
            title: self.name.clone(),
            body,
            guest: actor.is_empty(),
            lang,
            assets: STYLES.into(),
        };
        stock_shell::application_with_profile(
            app,
            headers,
            uri,
            content,
            Some(Navigation {
                path,
                menu,
                actions,
            }),
        )
        .await
    }
}

impl User {
    // users/_profile_sidebar.html.haml. Private profiles expose no contact information.
    fn sidebar(&self, actor: &str) -> String {
        let profile = &self.profile_details;
        let mut info = String::new();
        if self.visible(actor) {
            if let Some(bio) = present(&profile.bio) {
                info.push_str(&format!(
                    r#"<p class="profile-user-bio gl-mb-0">{}</p>"#,
                    escape(bio)
                ));
            }
            info.push_str(
                r#"<div class="gl-flex gl-flex-col gl-gap-3">
<h2 class="gl-text-base gl-my-0">Info</h2>
<div class="gl-grid gl-grid-cols-1 gl-gap-x-5 gl-gap-y-1 @sm:gl-grid-cols-2 @md:gl-grid-cols-1">"#,
            );
            let mut field = |icon: &str, label: &str| {
                info.push_str(&format!(
                    r#"<div class="gl-flex gl-gap-2 gl-mb-2">{}<span>{}</span></div>"#,
                    info_icon(icon),
                    escape(label)
                ));
            };
            if let Some(name) = present(&profile.pronunciation) {
                field("bullhorn", &format!("Pronounced as: {name}"))
            }
            let work = [present(&profile.job_title), present(&profile.organization)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" at ");
            if !work.is_empty() {
                field("work", &work)
            }
            if let Some(location) = present(&profile.location) {
                field("location", location)
            }
            field(
                "calendar",
                &format!("Member since {}", self.created_at.format("%B %-d, %Y")),
            );
            info.push_str("</div></div>");
            let mut contact = String::new();
            if let Some(address) = present(&profile.website_url)
                && let Ok(url) = url::Url::parse(address)
                && matches!(url.scheme(), "http" | "https")
            {
                contact.push_str(&format!(r#"<div class="gl-flex gl-gap-2">{}<a class="gl-text-default" target="_blank" rel="me noopener noreferrer nofollow" itemprop="url" href="{}">{}</a></div>"#,info_icon("earth"),escape(url.as_str()),escape(address)));
            }
            if let Some(email) = present(&self.public_email) {
                let email = escape(email);
                contact.push_str(&format!(r#"<div class="gl-flex gl-gap-2">{}<a class="gl-text-default" itemprop="email" href="mailto:{email}">{email}</a></div>"#,info_icon("mail")));
            }
            if !contact.is_empty() {
                info.push_str(&format!(r#"<div class="gl-flex gl-flex-col gl-gap-3 gl-text-default">
<h2 class="gl-text-base gl-my-0">Contact</h2><div class="gl-grid gl-grid-cols-2 gl-gap-x-5 gl-gap-y-2 @md:gl-grid-cols-1">{contact}</div></div>"#));
            }
        }
        format!(
            include_str!("../../../web/profile/sidebar.html"),
            info = info
        )
    }
}

fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.trim().is_empty())
}

fn info_icon(icon: &str) -> String {
    let sprite = stock_shell::SPRITE_ICONS;
    format!(
        r#"<svg class="s16 gl-fill-icon-subtle gl-mt-1 !gl-shrink-0" data-testid="{icon}-icon"><use href="{sprite}#{icon}"></use></svg>"#
    )
}
