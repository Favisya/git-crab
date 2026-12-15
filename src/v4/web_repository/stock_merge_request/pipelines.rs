use super::View;
use crate::{App, web::escape};

const CHUNKS: &[&str] = &[
    "/assets/webpack/14799.c2c5cc36.chunk.js",
    "/assets/webpack/28164.32cf93cd.chunk.js",
    "/assets/webpack/39956.fba5144d.chunk.js",
    "/assets/webpack/40084.9cb42181.chunk.js",
    "/assets/webpack/92669.a2ee82d6.chunk.js",
];

pub(super) fn enabled(app: &App) -> bool {
    app.stock_ce_assets
        .as_ref()
        .is_some_and(|assets| CHUNKS.iter().all(|asset| assets.contains(asset)))
}

pub(super) fn mount(view: &View) -> String {
    let path = escape(&view.path);
    let project_path = escape(&view.project_path);
    let id = view.project.api_id;
    format!(
        r#"<div id="commit-pipeline-table-view" data-endpoint="{path}/pipelines"
        data-graphql-path="/api/graphql" data-new-pipeline-path="/{project_path}/-/pipelines/new"
        data-project-full-path="{project_path}" data-project-id="{id}"></div>"#
    )
}
