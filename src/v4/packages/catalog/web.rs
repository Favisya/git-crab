//! GitLab CE's package registry uses a single Vue router for the catalog and package details.
mod details;
mod mutations;
pub(in crate::v4) use details::{Node, PackageId, detail};
pub(in crate::v4) use mutations::{
    DeleteFiles, DeletePackages, Deleted, delete_files, delete_packages,
};

use super::{Options, auth, group_rows, project_rows};
use crate::{
    App,
    access::{Permission, WebResult, internal},
    sessions::page_locale,
    v4::{
        VISIBLE_PROJECTS, find_from,
        graphql::{ApiRequest, graphql_error},
        web_repository::stock_shell,
    },
    web::escape,
};
use async_graphql::{Context, Enum, Error, Result};
use axum::{http::HeaderMap, response::Response};

pub(crate) async fn page(
    app: &App,
    headers: &HeaderMap,
    project: &str,
    id: Option<i64>,
) -> WebResult<Response> {
    let mut access = auth::grant(app, headers, project, Permission::Read).await?;
    if let Some(id) = id {
        super::detailed_package(&mut access, id).await?;
    }
    let can_delete = access.role.is_some_and(|role| role >= Permission::Maintain);
    let actor = access.actor;
    access.tx.commit().await.map_err(internal)?;
    let info = find_from(app, &actor, project, VISIBLE_PROJECTS).await?;
    let path = format!("{}/{}", info.owner, info.name);
    let settings = if can_delete {
        format!("/{path}/edit#js-shared-permissions")
    } else {
        String::new()
    };
    let body = format!(
        include_str!("../../../../web/packages.html"),
        path = escape(&path),
        settings = escape(&settings),
        origin = escape(app.origin.as_str()),
        delete = can_delete,
    );
    stock_shell::render(
        app,
        &info,
        &actor,
        stock_shell::Page {
            lang: page_locale(headers),
            active: "packages_registry",
            body: &body,
            assets: &stock_shell::scripts(&["pages.projects.packages.packages"]),
            id: "projects:packages:packages:index",
            type_id: &path,
            title: "Package registry",
            reference: None,
            globals: None,
        },
    )
    .await
}

#[derive(Enum, Clone, Copy, PartialEq, Eq)]
pub(in crate::v4) enum PackageTypeEnum {
    Composer,
    Conan,
    Generic,
    Maven,
    Npm,
    Nuget,
    Pypi,
    Rubygems,
    Debian,
    Helm,
    MlModel,
    TerraformModule,
    Rpm,
    Swift,
    Cargo,
    Golang,
}
#[derive(Enum, Clone, Copy, PartialEq, Eq)]
pub(in crate::v4) enum PackageStatus {
    Default,
    Hidden,
    Processing,
    Error,
    PendingDestruction,
    Deprecated,
}
#[derive(Enum, Clone, Copy, PartialEq, Eq)]
pub(in crate::v4) enum PackageSort {
    CreatedAsc,
    CreatedDesc,
    NameAsc,
    NameDesc,
    TypeAsc,
    TypeDesc,
    VersionAsc,
    VersionDesc,
}
#[derive(Enum, Clone, Copy, PartialEq, Eq)]
pub(in crate::v4) enum PackageGroupSort {
    CreatedAsc,
    CreatedDesc,
    NameAsc,
    NameDesc,
    TypeAsc,
    TypeDesc,
    VersionAsc,
    VersionDesc,
    ProjectAsc,
    ProjectDesc,
}

use crate::v4::graphql::web_connection::{Rows, Window};
pub(in crate::v4) type Packages = Rows<Node>;

pub(in crate::v4) struct Filter {
    pub name: Option<String>,
    pub version: Option<String>,
    pub kind: Option<PackageTypeEnum>,
    pub status: Option<PackageStatus>,
    pub sort: Option<String>,
}

pub(in crate::v4) async fn list(
    ctx: &Context<'_>,
    id: &str,
    group: bool,
    filter: Filter,
    window: Window,
) -> Result<Packages> {
    use async_graphql::InputType;
    let req = ctx.data::<ApiRequest>()?;
    let sort = filter
        .sort
        .unwrap_or_else(|| "CREATED_DESC".into())
        .to_ascii_lowercase();
    let (column, direction) = sort
        .rsplit_once('_')
        .ok_or_else(|| Error::new("Invalid sort"))?;
    let order_by = match column {
        "created" => "created_at",
        "project" => "project_path",
        other => other,
    };
    let options = Options {
        order_by: Some(order_by.to_owned()),
        sort: Some(direction.to_owned()),
        package_name: filter.name,
        package_version: filter.version,
        package_type: filter
            .kind
            .map(|k| k.to_value().to_string().to_ascii_lowercase()),
        status: filter
            .status
            .map(|s| s.to_value().to_string().to_ascii_lowercase()),
        ..Options::default()
    };
    let limit =
        if ctx.look_ahead().field("nodes").exists() || ctx.look_ahead().field("edges").exists() {
            window.limit
        } else {
            0
        };
    let catalog = if group {
        group_rows(&req.app, &req.headers, id, &options, limit, window.offset).await
    } else {
        project_rows(&req.app, &req.headers, id, &options, limit, window.offset).await
    }
    .map_err(graphql_error)?;
    let nodes = catalog.rows.into_iter().map(|row| {
        let permissions = row.can_delete();
        Node::new(row.package, permissions, &catalog.available)
    });
    Ok(window.results(catalog.total, nodes))
}
