//! CE projects/blob/{new,edit}. The upstream editor loads and updates existing
//! files over the repository files API and submits new files to the web route.
use super::{
    markdown,
    stock_shell::{self, with_path},
};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    repository::Repo,
    sessions::page_locale,
    v4::{Project, bad_request, files, readable_repository, templates},
    web::escape,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(super) struct NewFile {
    #[serde(default)]
    file_name: String,
    template: Option<String>,
}

pub(super) async fn page(
    app: &App,
    headers: &HeaderMap,
    project: &Project,
    repo: &Repo,
    reference: &str,
    path: &str,
    new_file: Option<NewFile>,
) -> WebResult<Response> {
    let edit = new_file.is_none();
    let branch = reference.strip_prefix("refs/heads/").ok_or_else(missing)?;
    if repo.permission < Permission::Write
        || !crate::v4::lifecycle::is_writable(
            &mut *app.db.acquire().await.map_err(internal)?,
            project.id,
        )
        .await?
    {
        return Err(missing());
    }
    let push = crate::protection::branches::Policy::load(&repo.path)
        .map_err(internal)?
        .can_push(branch.as_bytes(), repo.permission.level());
    let full = format!("{}/{}", project.owner, project.name);
    let cancel = if edit { "blob" } else { "tree" };
    let action = if edit { "update" } else { "create" };
    let route = |kind: &str| -> WebResult<String> {
        Ok(with_path(
            &app.origin,
            full.split('/')
                .chain(["-", kind])
                .chain(branch.split('/'))
                .chain(path.split('/').filter(|s| !s.is_empty())),
        )?
        .path()
        .to_owned())
    };
    let (title, entry, page_id) = if edit {
        (
            "Edit file",
            "pages.projects.blob.edit",
            "projects:blob:edit",
        )
    } else {
        ("New file", "pages.projects.blob.new", "projects:blob:new")
    };
    let (edit_attrs, filename, options, content) = if let Some(new_file) = new_file {
        let content = match (new_file.file_name.as_str(), new_file.template.as_deref()) {
            (".gitlab-ci.yml", Some(name)) => {
                templates::built_in("gitlab_ci_ymls", name).ok_or_else(missing)?
            }
            _ => "",
        };
        (
            String::new(),
            String::new(),
            json!({"label":"File name","id":"file_name","name":"file_name","value":new_file.file_name,"required":true,"placeholder":"Filename","testid":"file-name-field","class":"new-file-name js-file-path-name-input"}),
            content,
        )
    } else {
        let last = repo
            .read(
                &[
                    "--literal-pathspecs",
                    "log",
                    "-1",
                    "--format=%H",
                    reference,
                    "--",
                    path,
                ],
                128,
            )
            .await?;
        let last = std::str::from_utf8(&last).map_err(internal)?.trim();
        if last.is_empty() {
            return Err(missing());
        }
        let name = path.rsplit('/').next().unwrap_or_default();
        (
            format!(
                r#" data-blob-name="{}" data-last-commit-sha="{}""#,
                escape(name),
                escape(last)
            ),
            format!(r#" data-blob-filename="{}""#, escape(path)),
            json!({"label":"File path","id":"file_path","name":"file_path","value":path,"class":"new-file-path js-file-path-name-input"}),
            "",
        )
    };
    let suggested = format!(
        "{}-patch-{}",
        repo.actor,
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let body = format!(
        include_str!("../../../web/blob_editor.html"),
        action = action,
        edit_attrs = edit_attrs,
        push = push,
        cancel = route(cancel)?,
        empty = repo.commit(None).await?.is_none(),
        project = escape(&full),
        branch = escape(branch),
        content = escape(content),
        id = project.api_id,
        suggested = escape(&suggested),
        update = route(action)?,
        title = title,
        preview = route("preview")?,
        new_form = if edit { "" } else { " js-new-blob-form" },
        method = if edit { "put" } else { "post" },
        filename = filename,
        current_action = if edit { "edit" } else { "create" },
        templates = escape(&templates::editor(project.api_id).to_string()),
        options = escape(&options.to_string())
    );
    let assets = format!(
        r#"<link rel="stylesheet" href="/assets/page_bundles/editor-44f6ab0754ea16005ebcdfca3dd42a02fc986ba7abc951cd8ffd0f61cd4770cf.css">{}"#,
        stock_shell::scripts(&[entry])
    );
    let encoded = with_path(&app.origin, branch.split('/'))?;
    stock_shell::render(
        app,
        project,
        &repo.actor,
        stock_shell::Page {
            lang: page_locale(headers),
            active: "files",
            body: &body,
            assets: &assets,
            id: page_id,
            type_id: path,
            title,
            reference: Some((encoded.path().trim_start_matches('/'), "heads")),
            globals: None,
        },
    )
    .await
}

#[derive(Deserialize)]
pub(crate) struct Create {
    file_name: String,
    content: String,
    original_branch: Option<String>,
    branch_name: Option<String>,
    commit_message: String,
    create_merge_request: Option<String>,
}

pub(crate) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, name, _, tail)): Path<(String, String, String, String)>,
    Json(input): Json<Create>,
) -> WebResult<Json<Value>> {
    let project = format!("{owner}/{name}");
    let target = input
        .branch_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(input.original_branch.as_deref())
        .ok_or_else(missing)?;
    let source = input.original_branch.as_deref().unwrap_or(target);
    let parent = tail.strip_prefix(source).ok_or_else(missing)?;
    let file = if parent.is_empty() {
        input.file_name
    } else {
        format!(
            "{}/{}",
            parent.strip_prefix('/').ok_or_else(missing)?,
            input.file_name
        )
    };
    files::edit::web_change(
        &app,
        &headers,
        &project,
        files::edit::WebChange {
            branch: target,
            start: source,
            message: input.commit_message,
            path: file.clone(),
            content: Some(input.content),
            expected: None,
        },
    )
    .await?;
    let url = if source != target && input.create_merge_request.as_deref() == Some("1") {
        let mut mr = with_path(
            &app.origin,
            project.split('/').chain(["-", "merge_requests", "new"]),
        )?;
        mr.query_pairs_mut()
            .append_pair("merge_request[source_branch]", target)
            .append_pair("merge_request[target_branch]", source);
        mr
    } else {
        with_path(
            &app.origin,
            project
                .split('/')
                .chain(["-", "blob"])
                .chain(target.split('/'))
                .chain(file.split('/')),
        )?
    };
    Ok(Json(json!({"filePath":&url[url::Position::BeforePath..]})))
}

#[derive(Deserialize)]
pub(crate) struct Preview {
    content: String,
    file_path: Option<String>,
}

pub(crate) async fn preview(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, name, _, _)): Path<(String, String, String, String)>,
    Json(input): Json<Preview>,
) -> WebResult<Response> {
    let (_, repo) = readable_repository(&app, &headers, &format!("{owner}/{name}")).await?;
    if repo.permission < Permission::Write {
        return Err(missing());
    }
    if input.content.len() > 2 * 1024 * 1024 {
        return Err(bad_request("File is too large to preview"));
    }
    let html = if input
        .file_path
        .as_deref()
        .is_some_and(markdown::supports_path)
    {
        format!(
            r#"<div class="file-content md">{}</div>"#,
            markdown::render(&input.content)
        )
    } else {
        format!("<pre><code>{}</code></pre>", escape(&input.content))
    };
    Ok(axum::response::Html(html).into_response())
}

/// The CE delete modal sends multipart FormData to the blob's own webPath.
pub(crate) async fn remove(
    State(app): State<App>,
    headers: HeaderMap,
    Path((owner, name, _, tail)): Path<(String, String, String, String)>,
    mut form: axum::extract::Multipart,
) -> WebResult<Json<Value>> {
    let mut fields = std::collections::BTreeMap::new();
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|_| bad_request("Invalid delete form"))?
    {
        if let Some(key) = field.name()
            && matches!(
                key,
                "_method"
                    | "branch_name"
                    | "original_branch"
                    | "commit_message"
                    | "create_merge_request"
            )
        {
            fields.insert(
                key.to_owned(),
                field
                    .text()
                    .await
                    .map_err(|_| bad_request("Invalid delete field"))?,
            );
        }
    }
    let get = |key: &str| {
        fields
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    };
    if get("_method") != Some("delete") {
        return Err(missing());
    }
    let project = format!("{owner}/{name}");
    let branch = get("original_branch").ok_or_else(missing)?;
    let target = get("branch_name").unwrap_or(branch);
    let path = tail
        .strip_prefix(branch)
        .and_then(|v| v.strip_prefix('/'))
        .ok_or_else(missing)?;
    let (_, repo) = readable_repository(&app, &headers, &project).await?;
    let reference = format!("refs/heads/{branch}");
    let last = repo
        .read(
            &[
                "--literal-pathspecs",
                "log",
                "-1",
                "--format=%H",
                &reference,
                "--",
                path,
            ],
            128,
        )
        .await?;
    let expected = std::str::from_utf8(&last).map_err(internal)?.trim();
    if expected.is_empty() {
        return Err(missing());
    }
    files::edit::web_change(
        &app,
        &headers,
        &project,
        files::edit::WebChange {
            branch: target,
            start: branch,
            message: get("commit_message").ok_or_else(missing)?.into(),
            path: path.into(),
            content: None,
            expected: Some(expected.into()),
        },
    )
    .await?;
    let mut url = with_path(
        &app.origin,
        project
            .split('/')
            .chain(["-", "tree"])
            .chain(target.split('/')),
    )?;
    if branch != target && get("create_merge_request") == Some("1") {
        url = with_path(
            &app.origin,
            project.split('/').chain(["-", "merge_requests", "new"]),
        )?;
        url.query_pairs_mut()
            .append_pair("merge_request[source_branch]", target)
            .append_pair("merge_request[target_branch]", branch);
    } else if let Some((folder, _)) = path.rsplit_once('/')
        && repo
            .output(
                &["cat-file", "-t", &format!("refs/heads/{target}:{folder}")],
                16,
            )
            .await?
            .as_deref()
            == Some(b"tree\n")
    {
        url.path_segments_mut()
            .map_err(|_| internal("Invalid folder path"))?
            .extend(folder.split('/'));
    }
    Ok(Json(json!({"filePath":&url[url::Position::BeforePath..]})))
}
