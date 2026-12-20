//! CE projects/_sidebar and _stat_anchor_list, restricted to implemented project features.
use super::{sprite, with_path};
use crate::{
    App,
    access::{Permission, WebResult, internal},
    repository::{LIST_LIMIT, Repo},
    v4::{Project, graphql::blob_language, housekeeping, integrations::wiki, lifecycle},
    web::escape,
};
use std::{collections::BTreeMap, fmt::Write, time::Duration};

#[derive(Default)]
pub(super) struct Sidebar {
    pub languages: String,
    pub storage: String,
    pub buttons: String,
}

// GitLab CE vendor/languages.yml colors for GitCrab's recognized code files.
// Documentation and data files don't contribute to the programming language bar.
fn language(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match blob_language(path)? {
        "rust" => ("Rust", "#dea584"),
        "c" => ("C", "#555555"),
        "cpp" => ("C++", "#f34b7d"),
        "csharp" => ("C#", "#178600"),
        "css" => ("CSS", "#663399"),
        "go" => ("Go", "#00ADD8"),
        "html" => ("HTML", "#e34c26"),
        "javascript" | "jsx" => ("JavaScript", "#f1e05a"),
        "java" => ("Java", "#b07219"),
        "kotlin" => ("Kotlin", "#A97BFF"),
        "lua" => ("Lua", "#000080"),
        "php" => ("PHP", "#4F5D95"),
        "python" => ("Python", "#3572A5"),
        "ruby" => ("Ruby", "#701516"),
        "shell" => ("Shell", "#89e051"),
        "typescript" => ("TypeScript", "#3178c6"),
        "docker" => ("Dockerfile", "#384d54"),
        "make" => ("Makefile", "#427819"),
        _ => return None,
    })
}

fn files(tree: &[u8], description: bool) -> (String, Vec<&str>) {
    let mut sizes = BTreeMap::new();
    let mut root = Vec::new();
    for entry in tree.split(|&byte| byte == 0) {
        let Some((meta, path)) = std::str::from_utf8(entry)
            .ok()
            .and_then(|line| line.split_once('\t'))
        else {
            continue;
        };
        if !meta.starts_with("100") {
            continue;
        }
        if !path.contains('/') {
            root.push(path);
        }
        if let Some(key) = language(path)
            && let Some(size) = meta
                .split_whitespace()
                .next_back()
                .and_then(|n| n.parse::<u64>().ok())
            && size > 0
        {
            *sizes.entry(key).or_insert(0_u64) += size;
        }
    }
    let mut bar = String::new();
    if !sizes.is_empty() {
        let margin = if description { "" } else { " gl-mt-3" };
        write!(bar,r#"<div class="gl-mb-2{margin}"><div class="progress repository-languages-bar js-show-on-project-root">"#).unwrap();
        let total: u64 = sizes.values().sum();
        let mut ordered: Vec<_> = sizes.into_iter().collect();
        ordered.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
        for ((name, color), bytes) in ordered {
            let percent = 100.0 * bytes as f64 / total as f64;
            let title = escape(&format!(
                r#"<span class="repository-language-bar-tooltip-language">{name}</span>&nbsp;<span class="repository-language-bar-tooltip-share">{percent:.1}%</span>"#
            ));
            write!(bar, r#"<div class="progress-bar has-tooltip" style="width: {percent:.2}%; background-color:{color}" data-html="true" title="{title}"></div>"#).unwrap();
        }
        bar.push_str("</div></div>");
    }
    (bar, root)
}

async fn storage(app: &App, repo: &Repo, lang: &str) -> Option<String> {
    let usage = housekeeping::statistics(app, repo.id, &repo.actor)
        .await
        .ok()?;
    let mut bytes = usage["storage_size"].as_u64()?;
    if usage["repository_size"].as_u64()? == 0 {
        // Housekeeping may not have measured the first push yet.
        let size = repo
            .read(&["rev-list", "--disk-usage", "--objects", "--all"], 64)
            .await
            .ok()?;
        bytes += std::str::from_utf8(&size)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
    }
    let size = super::super::human_bytes(bytes);
    let label = if lang == "ru" {
        "Хранилище проекта"
    } else {
        "Project Storage"
    };
    let icon = sprite("disk", "gl-fill-icon-subtle gl-mr-3");
    Some(format!(
        r#"<li class="nav-item gl-leading-1"><div class="stat-text gl-flex gl-items-center !gl-px-0 !gl-pb-2 !gl-text-default">{icon}<strong class="project-stat-value">{size}</strong>&nbsp;{label}</div></li>"#
    ))
}

fn anchor(html: &mut String, link: &str, icon: &str, label: &str) {
    let (class, color) = if icon == "plus" {
        (
            "btn-link gl-button !gl-text-link",
            "gl-fill-icon-info gl-mr-3",
        )
    } else {
        ("btn-default", "gl-fill-icon-subtle gl-mr-3")
    };
    let icon = sprite(icon, color);
    let link = escape(link);
    write!(html,r#"<li class="nav-item gl-leading-1"><a class="nav-link stat-link !gl-px-0 !gl-pb-2 {class}" href="{link}">{icon}{label}</a></li>"#).unwrap();
}

pub(super) async fn build(
    app: &App,
    project: &Project,
    repo: &Repo,
    root: &str,
    lang: &str,
    empty: bool,
    ci_enabled: bool,
) -> WebResult<Sidebar> {
    let mut sidebar = Sidebar::default();
    let manage = repo.permission >= Permission::Maintain;
    let branch = &project.default_branch;
    let writable = repo.permission >= Permission::Write
        && lifecycle::is_writable(&mut *app.db.acquire().await.map_err(internal)?, project.id)
            .await?
        && crate::protection::branches::Policy::load(&repo.path)
            .map_err(internal)?
            .can_push(branch.as_bytes(), repo.permission.level());

    // Sidebar metadata is optional. Skip it on large trees instead of blocking the project page.
    let budget = Duration::from_millis(750);
    let tree = if empty {
        Some(Vec::new())
    } else {
        let head = format!("refs/heads/{branch}");
        let args = ["ls-tree", "-rlz", "--abbrev=4", &head, "--"];
        let (tree, size) = tokio::join!(
            tokio::time::timeout(budget, repo.read(&args, LIST_LIMIT)),
            async {
                if manage {
                    tokio::time::timeout(budget, storage(app, repo, lang))
                        .await
                        .ok()
                        .flatten()
                } else {
                    None
                }
            }
        );
        sidebar.storage = size.unwrap_or_default();
        tree.ok().and_then(Result::ok)
    };
    let ru = lang == "ru";
    let mut view = String::new();
    let mut add = String::new();
    if let Some(tree) = tree {
        let (bar, paths) = files(&tree, !project.description.is_empty());
        sidebar.languages = bar;
        let encoded = with_path(&app.origin, branch.split('/'))?;
        let branch = encoded.path();
        for (file, label, icon) in [
            ("README.md", "README", "doc-text"),
            ("LICENSE", "LICENSE", "scale"),
            ("CHANGELOG", "CHANGELOG", "doc-text"),
            ("CONTRIBUTING.md", "CONTRIBUTING", "doc-text"),
            ("CITATION.cff", "CITATION.cff", "doc-text"),
            (".gitlab-ci.yml", "CI/CD", "rocket"),
        ] {
            let ci = file == ".gitlab-ci.yml";
            if ci && !ci_enabled {
                continue;
            }
            if let Some(path) = paths.iter().find(|p| {
                p.eq_ignore_ascii_case(file)
                    || (!ci
                        && !label.contains('.')
                        && p.split('.')
                            .next()
                            .is_some_and(|stem| stem.eq_ignore_ascii_case(label)))
            }) {
                let name = with_path(&app.origin, [*path])?;
                let href = format!("{root}/-/blob{branch}{}", name.path());
                let label = match (ci, ru) {
                    (true, true) => "Конфигурация CI/CD",
                    (true, false) => "CI/CD configuration",
                    _ => label,
                };
                anchor(&mut view, &href, icon, label);
            } else if writable {
                let label = match (ci, ru) {
                    (true, true) => "Настроить CI/CD".to_owned(),
                    (true, false) => "Set up CI/CD".to_owned(),
                    (false, true) => format!("Добавить {label}"),
                    _ => format!("Add {label}"),
                };
                anchor(
                    &mut add,
                    &format!("{root}/-/new{branch}?file_name={file}"),
                    "plus",
                    &label,
                );
            }
        }
    }
    if wiki::links(app, project, &repo.actor).await?.builtin {
        anchor(
            &mut view,
            &format!("{root}/-/wikis"),
            "book",
            if ru { "Вики" } else { "Wiki" },
        );
    }
    if manage {
        anchor(
            &mut add,
            &format!("{root}/-/settings/integrations"),
            "plus",
            if ru {
                "Настроить интеграции"
            } else {
                "Configure Integrations"
            },
        );
    }
    if !view.is_empty() || !add.is_empty() {
        sidebar.buttons = format!(
            r#"<div class="project-page-sidebar-block gl-py-4 gl-border-b gl-border-b-subtle">
<div class="project-buttons gl-mb-2 js-show-on-project-root" data-testid="project-buttons">
<ul class="nav gl-gap-y-2 gl-gap-x-5">{view}{add}</ul></div></div>"#
        );
    }
    Ok(sidebar)
}
