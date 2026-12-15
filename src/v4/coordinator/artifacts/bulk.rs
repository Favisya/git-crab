use crate::{
    App,
    access::{Permission, WebResult, authenticated_v4, internal, lock_token},
    v4::{find, issues},
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};

pub(super) async fn expire_project(
    State(app): State<App>,
    Path(project): Path<String>,
    headers: HeaderMap,
) -> WebResult<StatusCode> {
    let (actor, credential) = authenticated_v4(&app.db, &headers).await?;
    let project = find(&app, &actor, &project).await?;
    let permission = Permission::from_role(&project.role)?;
    if permission < Permission::Maintain {
        return Err(issues::forbidden());
    }
    let mut tx = app.db.begin().await.map_err(internal)?;
    let permission =
        crate::push_access::lock_membership(&mut tx, project.id, &actor, permission).await?;
    lock_token(&mut tx, &actor, &credential).await?;
    if permission < Permission::Maintain {
        return Err(issues::forbidden());
    }
    // Let the normal collector remove released files. Traces live on the job itself.
    sqlx::query(
        "WITH eligible AS MATERIALIZED (
            SELECT j.id FROM ci_jobs j JOIN ci_pipelines p ON p.id=j.pipeline_id
            WHERE p.project_id=$1 AND j.finished_at IS NOT NULL AND forge_ci_artifacts_released(p.id)
         ), archives AS (
            UPDATE ci_job_artifacts a SET expires_at=statement_timestamp() FROM eligible e
            WHERE a.job_id=e.id AND a.file_type<>'trace'
              AND (a.expires_at IS NULL OR a.expires_at>statement_timestamp())
         )
         UPDATE ci_job_dotenv_reports d SET expires_at=statement_timestamp() FROM eligible e
         WHERE d.job_id=e.id AND (d.expires_at IS NULL OR d.expires_at>statement_timestamp())",
    )
    .bind(project.id)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(StatusCode::ACCEPTED)
}
