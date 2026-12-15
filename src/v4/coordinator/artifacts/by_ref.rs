use super::{App, HeaderMap, Path, Query, Response, State, WebResult};
use super::{
    Kind, QueryCredentials, archive_reader, bad_request, download_artifact, entry_response,
    internal, missing,
};
use crate::v4::{boolean, pipelines::SAME_PROJECT_CHILD_PIPELINE};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Transfer {
    Proxy,
    Direct,
}

#[derive(Deserialize)]
pub(super) struct Filter {
    job: String,
    #[serde(default, deserialize_with = "boolean")]
    search_recent_successful_pipelines: bool,
    #[serde(rename = "download_mode")]
    _download_mode: Option<Transfer>,
    #[serde(flatten)]
    credentials: QueryCredentials,
}

pub(super) async fn download(
    State(app): State<App>,
    Path((project, path)): Path<(String, String)>,
    Query(filter): Query<Filter>,
    headers: HeaderMap,
) -> WebResult<Response> {
    let (reference, entry) = if let Some(reference) = path.strip_suffix("/download") {
        (reference, None)
    } else if let Some((reference, name)) = path.rsplit_once("/raw/") {
        (reference, Some(name))
    } else {
        return Err(missing());
    };
    if reference.is_empty()
        || filter.job.is_empty()
        || reference.contains('\0')
        || filter.job.contains('\0')
    {
        return Err(bad_request("A ref and job name are required"));
    }
    let (mut tx, project) =
        archive_reader(&app, &project, &headers, &filter.credentials, false).await?;

    let hierarchy;
    let query = if filter.search_recent_successful_pipelines {
        "WITH recent AS (
            SELECT id FROM ci_pipelines WHERE project_id=$1
              AND coalesce(merge_request_ref,branch)=$2 AND status='success'
            ORDER BY id DESC LIMIT 100
        )
        SELECT j.id FROM recent p JOIN ci_jobs j ON j.pipeline_id=p.id
        JOIN ci_job_artifacts a ON a.job_id=j.id AND a.file_type='archive'
        WHERE j.name=$3 AND j.status='success' AND j.bridge_includes IS NULL
        ORDER BY p.id DESC,j.id DESC LIMIT 1"
    } else {
        hierarchy = format!(
            "WITH RECURSIVE latest AS (
            SELECT id,child_depth FROM ci_pipelines
            WHERE project_id=$1 AND coalesce(merge_request_ref,branch)=$2 AND status='success' AND child_depth=0
            ORDER BY id DESC LIMIT 1
        ), hierarchy(id,child_depth) AS (
            SELECT id,child_depth FROM latest
            UNION ALL
            {SAME_PROJECT_CHILD_PIPELINE}
        )
        SELECT j.id FROM hierarchy p JOIN ci_jobs j ON j.pipeline_id=p.id
        JOIN ci_job_artifacts a ON a.job_id=j.id AND a.file_type='archive'
        WHERE j.name=$3 AND NOT j.retried AND j.bridge_includes IS NULL
        ORDER BY p.id,j.id DESC LIMIT 1"
        );
        hierarchy.as_str()
    };
    let job = sqlx::query_scalar(query)
        .bind(project.id)
        .bind(reference)
        .bind(&filter.job)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?
        .ok_or_else(missing)?;
    if let Some(entry) = entry {
        return entry_response(tx, &project, job, entry, &headers, false).await;
    }
    let response = download_artifact(&mut tx, &project, job, Kind::Archive, &headers).await?;
    tx.commit().await.map_err(internal)?;
    Ok(response)
}
