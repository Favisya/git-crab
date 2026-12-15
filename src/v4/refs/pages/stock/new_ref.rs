use super::{Kind, readable_repository, stock_shell, with_path, write};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
    repository::Repo,
    v4::{Project, input::Input},
    web::escape,
};
use axum::{
    Extension, Form,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use serde::Deserialize;

const REF_PICKER: &str = "/assets/webpack/14662.a5aa16c9.chunk.js";
const BRANCH_ENTRY: &str = "/assets/webpack/pages.projects.branches.new.df1c72b7.chunk.js";
const BRANCH_ASSETS: &str = r#"<script defer src="/assets/webpack/pages.projects.branches.new.df1c72b7.chunk.js"></script>"#;
const TAG_ENTRY: &str = "/assets/webpack/pages.projects.tags.new.8db22008.chunk.js";
const TAG_ASSETS: &str = concat!(
    r#"<script defer src="/assets/webpack/31639.7fb853a3.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/43064.5f1df33e.chunk.js"></script>"#,
    r#"<script defer src="/assets/webpack/pages.projects.tags.new.8db22008.chunk.js"></script>"#,
);

pub(super) fn entries(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Branches => &[REF_PICKER, BRANCH_ENTRY],
        Kind::Tags => &[
            "/assets/webpack/31639.7fb853a3.chunk.js",
            "/assets/webpack/43064.5f1df33e.chunk.js",
            REF_PICKER,
            TAG_ENTRY,
        ],
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(in crate::v4::refs::pages) struct RefForm {
    branch_name: String,
    tag_name: String,
    #[serde(rename = "ref")]
    source: Option<String>,
    message: Option<String>,
}

pub(super) async fn page(
    app: &App,
    headers: &HeaderMap,
    project: &Project,
    repo: &Repo,
    kind: Kind,
    form: RefForm,
    error: Option<&str>,
) -> WebResult<Response> {
    let root = repo
        .project_url
        .as_ref()
        .ok_or_else(|| internal("missing project URL"))?;
    let (tab, id, label, singular, assets) = match kind {
        Kind::Branches => (
            "branches",
            "projects:branches:new",
            "New branch",
            "branch",
            BRANCH_ASSETS,
        ),
        Kind::Tags => ("tags", "projects:tags:new", "New tag", "tag", TAG_ASSETS),
    };
    let ref_name = escape(form.source.as_deref().unwrap_or(&project.default_branch));
    let selector = format!(
        r#"<label for="ref">Create from</label>
<div class="js-new-{singular}-ref-selector" data-project-id="{}" data-default-branch-name="{ref_name}" data-hidden-input-name="ref"></div>
<div class="form-text gl-text-subtle">Existing branch name, tag, or commit SHA</div>"#,
        project.api_id,
    );
    let action = escape(with_path(root, &["-", tab])?.path());
    let body = match kind {
        Kind::Branches => {
            let (invalid, invalid_attrs) = if error.is_some() {
                (
                    " is-invalid",
                    r#" aria-invalid="true" aria-describedby="branch_name_error""#,
                )
            } else {
                ("", "")
            };
            format!(
                r#"<div class="gl-mb-5"><h1 class="gl-heading-1">New branch</h1></div>
<form action="{action}" method="post" id="new-branch-form" class="js-create-branch-form" novalidate>
<div class="form-group gl-max-w-80"><label for="branch_name">Branch name</label>
<input type="text" name="branch_name" id="branch_name" value="{branch}" class="form-control js-branch-name monospace gl-rounded-lg{invalid}" required autofocus{invalid_attrs}>
<div class="form-text gl-text-danger js-branch-name-error" id="branch_name_error" aria-live="assertive">{error}</div></div>
<div class="form-group gl-max-w-80">{selector}</div>
<button type="submit" class="btn gl-button btn-confirm gl-mr-3">Create branch</button>
<a href="{action}" class="btn gl-button btn-default">Cancel</a></form>"#,
                branch = escape(&form.branch_name),
                error = escape(error.unwrap_or_default()),
            )
        }
        Kind::Tags => {
            let release = with_path(root, &["-", "releases", "new"])?;
            let error = error.map_or_else(String::new, |error| {
                format!(
                    r#"<div class="gl-alert gl-alert-danger" role="alert">{}</div>"#,
                    escape(error)
                )
            });
            format!(
                r#"{error}<div class="gl-mb-5"><h1 class="gl-heading-1">New tag</h1>
<p>Do you want to create a release with the new tag? You can do that in the <a href="{release}">new release page</a>.</p></div>
<form action="{action}" method="post" id="new-tag-form" class="common-note-form tag-form js-quick-submit">
<div class="form-group row"><div class="gl-col-sm-12"><label for="tag_name">Tag name</label>
<input type="text" name="tag_name" id="tag_name" value="{tag}" class="form-control" data-testid="tag-name-field" required autofocus></div></div>
<div class="form-group row"><div class="gl-col-sm-auto create-from">{selector}</div></div>
<div class="form-group row"><div class="gl-col-sm-12"><label for="message">Message</label>
<textarea name="message" id="message" class="form-control" rows="5" data-testid="tag-message-field">{message}</textarea>
<div class="form-text gl-text-subtle">Optionally, add a message to the tag. Leaving this blank creates a <a href="https://git-scm.com/book/en/v2/Git-Basics-Tagging" target="_blank" rel="noopener noreferrer">lightweight tag.</a></div></div></div>
<div class="gl-flex"><button type="submit" class="btn gl-button btn-confirm gl-mr-3" data-testid="create-tag-button">Create tag</button>
<a href="{action}" class="btn gl-button btn-default">Cancel</a></div></form>"#,
                release = escape(release.path()),
                tag = escape(&form.tag_name),
                message = escape(form.message.as_deref().unwrap_or_default()),
            )
        }
    };
    let title = format!(
        "{label} · {} / {} · GitLab",
        project.namespace_full_name, project.display_name
    );
    stock_shell::render(
        app,
        project,
        &repo.actor,
        stock_shell::Page {
            lang: crate::sessions::page_locale(headers),
            active: tab,
            body: &body,
            assets,
            id,
            type_id: "",
            title: &title,
            reference: None,
            globals: None,
        },
    )
    .await
}

pub(in crate::v4::refs::pages) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Extension(kind): Extension<Kind>,
    Path((owner, name)): Path<(String, String)>,
    Form(form): Form<RefForm>,
) -> WebResult<Response> {
    if !super::enabled(&app, kind, "new") {
        return Err(missing());
    }
    let id = format!("{owner}/{name}");
    let (project, repo) = readable_repository(&app, &headers, &id).await?;
    if repo.permission < Permission::Write {
        return Err(missing());
    }
    let root = repo
        .project_url
        .as_ref()
        .ok_or_else(|| internal("missing project URL"))?;
    let (prefix, name) = match kind {
        Kind::Branches => ("refs/heads/", &form.branch_name),
        Kind::Tags => ("refs/tags/", &form.tag_name),
    };
    match crate::v4::refs::one(&repo, prefix, name).await {
        Ok(_) => {
            let error = match kind {
                Kind::Branches => "Branch already exists".to_owned(),
                Kind::Tags => format!("Tag {name} already exists"),
            };
            return page(&app, &headers, &project, &repo, kind, form, Some(&error)).await;
        }
        Err(error) if error.0 == StatusCode::NOT_FOUND => {}
        Err(error) => return Err(error),
    }
    let (target, result) = match kind {
        Kind::Branches => {
            let mut target = with_path(root, &["-", "tree"])?;
            target
                .path_segments_mut()
                .map_err(|_| internal("missing project URL"))?
                .extend(form.branch_name.split('/'));
            let data = write::NewBranch {
                branch: form.branch_name.clone(),
                source: form
                    .source
                    .as_deref()
                    .unwrap_or(&project.default_branch)
                    .to_owned(),
            };
            let result =
                write::create_branch(State(app.clone()), headers.clone(), Path(id), Input(data))
                    .await;
            (target, result)
        }
        Kind::Tags => {
            let target = with_path(root, &["-", "tags", &form.tag_name])?;
            let data = write::NewTag {
                tag_name: form.tag_name.clone(),
                source: form.source.clone().unwrap_or_default(),
                message: form.message.clone(),
            };
            let result =
                write::create_tag(State(app.clone()), headers.clone(), Path(id), Input(data)).await;
            (target, result)
        }
    };
    match result {
        Ok(_) => {
            let mut response = Redirect::to(target.path()).into_response();
            *response.status_mut() = StatusCode::FOUND;
            Ok(response)
        }
        Err(error) if error.0 == StatusCode::FORBIDDEN => Err(missing()),
        Err(error) if error.0 == StatusCode::BAD_REQUEST => {
            page(&app, &headers, &project, &repo, kind, form, Some(error.1)).await
        }
        Err(error) => Err(error),
    }
}
