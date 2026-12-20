//! The shared/snippets list and visibility tabs use the same ACL snapshot as REST.
use super::{ProjectScope, Scope, escape};
use crate::{
    App,
    access::WebResult,
    v4::{
        Pagination,
        snippets::{Filter, ListedSnippet, page_rows},
        web_repository::stock_shell::SPRITE_ICONS,
    },
};
use axum::http::Uri;
use chrono::{DateTime, Utc};
use serde::Deserialize;

#[derive(Default, Deserialize)]
pub(super) struct Query {
    #[serde(flatten)]
    paging: Pagination,
    scope: Option<String>,
}

pub(super) fn visibility(level: &str) -> (&'static str, u8, &'static str) {
    match level {
        "public" => ("Public", 20, "earth"),
        "internal" => ("Internal", 10, "shield"),
        _ => ("Private", 0, "lock"),
    }
}

fn time(date: DateTime<Utc>) -> String {
    include_str!("../../../../web/snippets/time.html")
        .replace("@DATE@", &date.format("%b %-d, %Y").to_string())
        .replace("@TIME@", &date.format("%b %-d, %Y %-I:%M%P").to_string())
        .replace("@ISO@", &date.to_rfc3339())
}

fn row(row: &ListedSnippet, own: bool) -> String {
    let snippet = &row.snippet;
    let (label, level, icon) = visibility(&snippet.visibility);
    let count = snippet.file_paths.len();
    let files = if count == 1 {
        "1 file".into()
    } else {
        format!("{count} files")
    };
    let project = row
        .project_path
        .as_deref()
        .map(|path| format!("/{}", escape(path)))
        .unwrap_or_default();
    let reference = if own && !project.is_empty() {
        format!(
            r#" in <a href="{project}">{}</a>"#,
            project.trim_start_matches('/')
        )
    } else {
        String::new()
    };
    include_str!("../../../../web/snippets/item.html")
        .replace("@PROJECT@", &reference)
        .replace("@PATH@", &format!("{project}/-/snippets/{}", snippet.id))
        .replace("@ID@", &snippet.id.to_string())
        .replace("@AUTHOR_ID@", &snippet.author_id.to_string())
        .replace("@OWNER@", &escape(&snippet.owner))
        .replace("@CREATED@", &time(snippet.created_at))
        .replace("@UPDATED@", &time(snippet.updated_at))
        .replace("@COUNT@", &count.to_string())
        .replace("@FILES@", &files)
        .replace("@ICONS@", SPRITE_ICONS)
        .replace("@VISIBILITY@", label)
        .replace("@LEVEL@", &level.to_string())
        .replace("@ICON@", icon)
        .replace("@NAME@", &escape(&row.author_name))
        .replace("@TITLE@", &escape(&snippet.title))
}

fn empty(title: &str, actions: &str) -> String {
    include_str!("../../../../web/snippets/empty.html")
        .replace("@TITLE@", title)
        .replace("@ACTIONS@", actions)
}

pub(super) async fn index(
    app: &App,
    actor: &str,
    uri: &Uri,
    query: Query,
    project: Option<&ProjectScope>,
    can_create: bool,
) -> WebResult<String> {
    let scope = if project.is_some() {
        Scope::Project
    } else if uri.path() == "/explore/snippets" {
        Scope::Public
    } else {
        Scope::Own
    };
    let selected = match query.scope.as_deref() {
        Some("are_private") => Some("private"),
        Some("are_internal") => Some("internal"),
        Some("are_public") => Some("public"),
        _ => None,
    }
    .filter(|_| !matches!(scope, Scope::Public));
    let filter = Filter {
        paging: query.paging,
        created_after: None,
        created_before: None,
    };
    let (page, rows, counts) = page_rows(
        app,
        actor,
        filter,
        scope,
        project.map(|p| p.path.as_str()),
        selected,
    )
    .await?;
    let button = if can_create {
        let path = project
            .map(|p| format!("/{}", escape(&p.path)))
            .unwrap_or_default();
        include_str!("../../../../web/snippets/button.html")
            .replace("@PATH@", &format!("{path}/-/snippets/new"))
    } else {
        String::new()
    };
    if counts.total == 0 && !matches!(scope, Scope::Public) {
        if actor.is_empty() {
            return Ok(empty("There are no snippets to show.", ""));
        }
        let actions = include_str!("../../../../web/snippets/start.html").replace(
            "@BUTTON@",
            &button.replace(
                r#"btn-confirm ""#,
                r#"btn-confirm !gl-ml-0" data-testid="create-first-snippet-link""#,
            ),
        );
        return Ok(empty("Get started with snippets", &actions));
    }
    let mut tabs = String::new();
    let mut pagination = String::new();
    for (filter, title, count) in [
        (None, "All", counts.total),
        (Some("private"), "Private", counts.private),
        (Some("internal"), "Internal", counts.internal),
        (Some("public"), "Public", counts.public),
    ] {
        if filter == Some("private") && project.is_some_and(|p| p.level < 10) {
            continue;
        }
        let active = selected == filter;
        let query = filter
            .map(|key| format!("scope=are_{key}"))
            .unwrap_or_default();
        if active {
            pagination = page.pagination(count, &query);
        }
        let mut path = escape(uri.path());
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query);
        }
        tabs.push_str(
            &include_str!("../../../../web/snippets/tab.html")
                .replace(
                    "@ACTIVE@",
                    if active {
                        " active gl-tab-nav-item-active"
                    } else {
                        ""
                    },
                )
                .replace("@PATH@", &path)
                .replace("@TITLE@", title)
                .replace("@COUNT@", &count.to_string()),
        );
    }
    let tabs = include_str!("../../../../web/snippets/tabs.html").replace("@TABS@", &tabs);
    let list = if rows.is_empty() {
        empty("There are no snippets found", "")
    } else {
        let items = rows
            .iter()
            .map(|r| row(r, matches!(scope, Scope::Own)))
            .collect::<String>();
        format!(r#"<ul class="gl-p-0 gl-list-none">{items}</ul>{pagination}"#)
    };
    let template = match scope {
        Scope::Public => include_str!("../../../../web/snippets/explore.html").to_owned(),
        Scope::Project => {
            let controls = if actor.is_empty() {
                ""
            } else {
                include_str!("../../../../web/snippets/project.html")
            };
            format!(r#"<h1 class="gl-sr-only">Snippets</h1>{controls}@LIST@"#)
        }
        _ => include_str!("../../../../web/snippets/personal.html").to_owned(),
    };
    Ok(template
        .replace("@BUTTON@", &button)
        .replace("@TABS@", &tabs)
        .replace("@LIST@", &list))
}
