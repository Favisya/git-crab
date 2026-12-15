use super::{Release, release_sources, web_assets};
use crate::{
    App,
    access::{WebResult, internal},
    repository::Repo,
    v4::{
        notes::webhook::absolute_image_urls,
        webhooks::{self, payload},
    },
};
use chrono::SecondsFormat;
use serde_json::{Value, json};
use sqlx::PgConnection;

pub(super) async fn emit(
    app: &App,
    db: &mut PgConnection,
    repo: &Repo,
    release: &Release,
    action: &str,
    commit: Option<&Value>,
) -> WebResult<()> {
    if !webhooks::subscribed(db, repo.id, "release")
        .await
        .map_err(internal)?
    {
        return Ok(());
    }
    let project = payload::Project::load(db, repo.id).await?;
    let project_payload = project.attributes(app)?;
    let commit = match commit {
        Some(row) => payload::commit_attributes(row, &project_payload)?,
        None => payload::commit(repo, &project_payload, &release.commit_sha).await?,
    };
    let links: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(jsonb_build_object('id',id,'name',name,'link_type',link_type,'url',url)
             ORDER BY id),'[]'::jsonb) FROM release_links WHERE release_id=$1",
    )
    .bind(release.id)
    .fetch_one(&mut *db)
    .await
    .map_err(internal)?;
    let url = web_assets::release_url_at(app, &project.path, Some(&release.tag_name))?;
    let sources = release_sources(app, &project.path, &release.tag_name)?;
    let count = sources.len() + links.as_array().map_or(0, Vec::len);
    let data = json!({
        "id":release.api_id,"created_at":release.created_at.to_rfc3339_opts(SecondsFormat::Millis,true),
        "released_at":release.released_at.to_rfc3339_opts(SecondsFormat::Millis,true),
        "name":release.name,"description":absolute_image_urls(&release.description,&app.origin,project.api_id),
        "tag":release.tag_name,"object_kind":"release","project":project_payload,"url":url.as_str(),
        "action":action,"assets":{"count":count,"links":links,"sources":sources},
        "commit":commit,
    });
    webhooks::enqueue(db, repo.id, "release", &data)
        .await
        .map_err(internal)
}
