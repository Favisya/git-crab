use super::{
    ci_jobs, issues, pipeline_create, pipeline_retry::MirrorSource, pipelines, refs::write,
};
use crate::{
    App,
    access::{Permission, WebResult, internal, missing},
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Default)]
pub(super) struct Options {
    #[serde(default)]
    force: bool,
}

pub(super) async fn job(
    State(app): State<App>,
    Path((project, id)): Path<(String, i64)>,
    headers: HeaderMap,
    Query(options): Query<Options>,
) -> WebResult<(StatusCode, Json<Value>)> {
    cancel(&app, &project, &headers, Target::Job(id), options.force).await?;
    Ok((
        StatusCode::CREATED,
        ci_jobs::detail(State(app), Path((project, id)), headers).await?,
    ))
}

pub(super) async fn pipeline(
    State(app): State<App>,
    Path((project, id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> WebResult<Json<Value>> {
    let project = cancel(&app, &project, &headers, Target::Pipeline(id), false).await?;
    pipelines::by_id(&app, project, id).await
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Pipeline(i64),
    RetryPipeline(i64),
    Job(i64),
    PlayJob(i64),
    RetryJob(i64),
}

pub(super) struct LockedPipeline {
    pub project: uuid::Uuid,
    pub pipeline: i64,
    pub actor: String,
    pub permission: Permission,
    pub tx: sqlx::Transaction<'static, sqlx::Postgres>,
    pub mirror_source: Option<(i64, i64)>,
    _source_policy: Option<std::fs::File>,
    _policy: std::fs::File,
}

pub(super) async fn lock(
    app: &App,
    id: &str,
    headers: &HeaderMap,
    target: Target,
    force: bool,
) -> WebResult<LockedPipeline> {
    let (project, repo, token) = write::writable(app, headers, id).await?;
    let source = match target {
        Target::RetryPipeline(pid) => MirrorSource::find(app, &repo, pid).await?,
        _ => None,
    };
    // Match the source-before-downstream pipeline lock order used by trigger
    // creation and cancellation. Hold both policies through the same commit.
    let source_policy = match &source {
        Some(source) => Some(pipeline_create::lock_policy(&source.repo).await?),
        None => None,
    };
    let (policy, mut tx, permission) =
        pipeline_create::management_lease(app, &repo, &token).await?;
    let number = match target {
        Target::Pipeline(pid) => pid,
        Target::RetryPipeline(pid) => {
            let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended('ci-retry:' || $1::uuid::text || ':' || $2::bigint::text,0))")
                .bind(project.id).bind(pid).fetch_one(&mut *tx).await.map_err(internal)?;
            if !acquired {
                return Err(crate::access::WebError(StatusCode::CONFLICT,"Pipeline is already being retried"));
            }
            pid
        }
        Target::Job(job) | Target::PlayJob(job) | Target::RetryJob(job) => sqlx::query_scalar("SELECT j.pipeline_id FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id WHERE j.id=$1 AND c.project_id=$2 AND ($3 OR j.bridge_includes IS NULL)")
            .bind(job).bind(project.id).bind(!matches!(target, Target::Job(_))).fetch_optional(&mut *tx).await.map_err(internal)?.ok_or_else(missing)?,
    };
    let mirror_source = match source {
        Some(source) => source.lock(&mut tx).await?,
        None => None,
    };
    let (name, tag, imported): (String, bool, bool) = sqlx::query_as(
        "SELECT branch,tag,imported_history FROM ci_pipelines
         WHERE id=$1 AND project_id=$2 FOR UPDATE",
    )
    .bind(number)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .ok_or_else(missing)?;
    if imported {
        return Err(crate::access::WebError(
            StatusCode::FORBIDDEN,
            "Imported CI history cannot be executed",
        ));
    }
    if (force && permission < Permission::Maintain)
        || !pipeline_create::ref_allowed(&repo, &name, tag, permission).await?
    {
        return Err(issues::forbidden());
    }
    if let Target::Job(job) | Target::PlayJob(job) = target
        && sqlx::query_scalar("SELECT ci_job_has_outdated_deployment($1)")
            .bind(job)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?
    {
        return Err(issues::forbidden());
    }
    Ok(LockedPipeline {
        project: project.id,
        pipeline: number,
        actor: repo.actor,
        permission,
        tx,
        mirror_source,
        _source_policy: source_policy,
        _policy: policy,
    })
}

pub(super) async fn cancel(
    app: &App,
    id: &str,
    headers: &HeaderMap,
    target: Target,
    force: bool,
) -> WebResult<uuid::Uuid> {
    let LockedPipeline {
        project,
        pipeline: number,
        mut tx,
        _policy,
        ..
    } = lock(app, id, headers, target, force).await?;
    let job = match target {
        Target::Pipeline(_) | Target::RetryPipeline(_) => None,
        Target::Job(id) | Target::PlayJob(id) | Target::RetryJob(id) => Some(id),
    };
    let changed = cancel_jobs(&mut tx, number, job, force)
        .await
        .map_err(internal)?;
    if changed && job.is_none() {
        cancel_children(&mut tx, project, number)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(project)
}

// Serialize with claim, finish, expiry and concurrent cancellation under the pipeline lock.
async fn cancel_jobs(
    db: &mut sqlx::PgConnection,
    pipeline: i64,
    job: Option<i64>,
    force: bool,
) -> sqlx::Result<bool> {
    let changed = sqlx::query("UPDATE ci_jobs SET
        status=CASE WHEN status='running' AND graceful_cancel THEN 'canceling' ELSE 'canceled' END,
        finished_at=CASE WHEN status='running' AND graceful_cancel THEN NULL ELSE clock_timestamp() END,
        scheduled_at=NULL,scheduled_retry_at=NULL,scheduled_denials=0,
        bridge_canceled=bridge_canceled OR bridge_strategy IS NOT NULL
        WHERE pipeline_id=$1 AND ($2::bigint IS NULL OR id=$2) AND
        ((NOT $3 AND status IN ('created','manual','scheduled','pending','running')) OR ($3 AND status='canceling'))")
        .bind(pipeline).bind(job).bind(force).execute(&mut *db).await?.rows_affected() != 0;
    if changed {
        crate::ci::advance(db, pipeline).await?;
    }
    Ok(changed)
}

async fn cancel_children(
    db: &mut sqlx::PgConnection,
    project: uuid::Uuid,
    pipeline: i64,
) -> sqlx::Result<()> {
    let mut parents = vec![pipeline];
    for _ in 0..2 {
        // Read each set of links after locking its parents. A worker may have
        // added a grandchild while cancellation was waiting for its child lock.
        let children: Vec<i64> = sqlx::query_scalar(
            "SELECT c.id FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.downstream_pipeline_id
             WHERE j.pipeline_id=ANY($1) AND NOT j.retried AND c.project_id=$2
             ORDER BY c.id FOR UPDATE OF c",
        )
        .bind(&parents)
        .bind(project)
        .fetch_all(&mut *db)
        .await?;
        if children.is_empty() {
            break;
        }
        for &child in &children {
            cancel_jobs(db, child, None, false).await?;
        }
        parents = children;
    }
    Ok(())
}
