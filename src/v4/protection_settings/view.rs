use super::{App, WebResult, forms};
use crate::{
    access::internal,
    protection::{branches, compile_patterns, tags},
    repository::{LIST_LIMIT, Repo},
    sessions::page_locale,
    v4::{Project, web_repository::stock_shell},
    web::escape,
};
use axum::{http::HeaderMap, response::Response};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const STYLES: &str = r#"<link rel="stylesheet" href="/assets/page_bundles/settings-0a85475764aef5d8a80b73119c49c8580f964282e87b0e6ba3802792c53f78e9.css">"#;
const BADGE: &str = r#"<span class="gl-badge badge badge-pill badge-info"><span class="gl-badge-content">default</span></span>"#;
const SPRITE: &str = stock_shell::SPRITE_ICONS;

pub(super) async fn render(
    app: &App,
    headers: &HeaderMap,
    info: &Project,
    repo: &Repo,
    details: bool,
) -> WebResult<Response> {
    let project = format!("{}/{}", info.owner, info.name);
    let (body, id, title, entry, globals) = if details {
        (
            format!(
                include_str!("../../../web/settings/repository/details.html"),
                project = escape(&project)
            ),
            "projects:settings:branch_rules:index",
            "Branch rules",
            "pages.projects.settings.branch_rules",
            None,
        )
    } else {
        let (body, globals) = repository(info, repo, &project).await?;
        (
            body,
            "projects:settings:repository:show",
            "Repository",
            "pages.projects.settings.repository.show",
            Some(globals),
        )
    };
    let assets = format!("{STYLES}{}", stock_shell::scripts(&[entry]));
    stock_shell::render(
        app,
        info,
        &repo.actor,
        stock_shell::Page {
            lang: page_locale(headers),
            active: "repository",
            body: &body,
            assets: &assets,
            id,
            type_id: &project,
            title,
            reference: None,
            globals,
        },
    )
    .await
}

fn selected(level: u8) -> String {
    escape(&forms::items(level).to_string())
}

async fn repository(info: &Project, repo: &Repo, project: &str) -> WebResult<(String, Value)> {
    // Resolve both annotated and lightweight tags without spawning Git per row.
    let fields = [
        "for-each-ref",
        "--sort=refname",
        "--format=%(refname)%09%(objectname)%09%(committerdate:iso-strict)%09%(*objectname)%09%(*committerdate:iso-strict)",
        "refs/heads",
        "refs/tags",
    ];
    let (output, branches, tags) = tokio::try_join!(
        repo.read(&fields, LIST_LIMIT),
        branches::list(repo),
        tags::list(repo)
    )?;
    let refs = output
        .split(|b| *b == b'\n')
        .filter_map(|line| {
            let mut fields = std::str::from_utf8(line).ok()?.split('\t');
            let name = fields.next()?;
            let (oid, date) = (fields.next()?, fields.next()?);
            let (commit, time) = (fields.next()?, fields.next()?);
            Some((
                name,
                if commit.is_empty() {
                    (oid, date)
                } else {
                    (commit, time)
                },
            ))
        })
        .collect::<BTreeMap<_, _>>();
    let project = escape(project);
    let open = |prefix: &str, protected: &dyn Fn(&str) -> bool| {
        refs.keys()
            .filter_map(|reference| reference.strip_prefix(prefix))
            .filter(|name| !protected(name))
            .map(|name| json!({"id":name,"text":name,"title":name}))
            .collect::<Vec<_>>()
    };
    let levels = json!({"roles":[
        {"id":30,"text":"Developers + Maintainers","before_divider":true},
        {"id":40,"text":"Maintainers","before_divider":true},
        {"id":0,"text":"No one","before_divider":true}
    ]});
    let globals = json!({
        "current_project_id":info.api_id,
        "abilities":{"adminProtectedBranch":true},
        "open_branches":open("refs/heads/",&|name|branches.contains_key(name)),
        "open_tags":open("refs/tags/",&|name|tags.contains_key(name)),
        "merge_access_levels":levels,"push_access_levels":levels,"create_access_levels":levels,
    });
    let branch_rows = branches
        .iter()
        .enumerate()
        .map(|(index, (name, access))| {
            format!(
                include_str!("../../../web/settings/repository/branch.html"),
                project = project,
                key = forms::key(name),
                id = index + 1,
                name = escape(name),
                badge = if name == &info.default_branch {
                    BADGE
                } else {
                    ""
                },
                push = access.push_access_level,
                merge = access.merge_access_level,
                force = access.allow_force_push,
                push_items = selected(access.push_access_level),
                merge_items = selected(access.merge_access_level)
            )
        })
        .collect::<String>();
    let branch_list = if branches.is_empty() {
        r#"<div class="gl-text-subtle">No branches are protected.</div>"#.to_string()
    } else {
        format!(
            include_str!("../../../web/settings/repository/branches.html"),
            rows = branch_rows,
            sprite = SPRITE
        )
    };
    let patterns = compile_patterns(tags.keys()).map_err(internal)?;
    let mut totals = vec![0; tags.len()];
    for tag in refs
        .keys()
        .filter_map(|name| name.strip_prefix("refs/tags/"))
    {
        for index in patterns.matches(tag.as_bytes()).iter() {
            totals[index] += 1;
        }
    }
    let mut tag_rows = String::new();
    for (index, (name, level)) in tags.iter().enumerate() {
        let matches = if name.contains('*') {
            format!(
                "{} matching tag{}",
                totals[index],
                if totals[index] == 1 { "" } else { "s" }
            )
        } else if let Some((commit, time)) = refs.get(format!("refs/tags/{name}").as_str())
            && !time.is_empty()
        {
            let time = escape(time);
            format!(
                r#"<a class="commit-sha" href="/{project}/-/commit/{commit}">{}</a> <time class="js-timeago" datetime="{time}">{time}</time>"#,
                &commit[..8]
            )
        } else {
            "(tag was removed from repository)".to_string()
        };
        tag_rows.push_str(&format!(
            include_str!("../../../web/settings/repository/tag.html"),
            project = project,
            key = forms::key(name),
            id = index + 1,
            name = escape(name),
            level = level,
            matches = matches,
            items = selected(*level)
        ));
    }
    let tag_list = if tags.is_empty() {
        r#"<div class="gl-text-subtle">No tags are protected.</div>"#.to_string()
    } else {
        format!(
            include_str!("../../../web/settings/repository/tags.html"),
            rows = tag_rows
        )
    };
    let html = format!(
        include_str!("../../../web/settings/repository/show.html"),
        project = project,
        id = info.api_id,
        sprite = SPRITE,
        branches = branch_list,
        tags = tag_list,
        branch_count = branches.len(),
        tag_count = tags.len()
    );
    Ok((html, globals))
}
