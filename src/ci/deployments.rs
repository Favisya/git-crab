use sqlx::PgConnection;

// Called under the same pipeline lock as advance. Allocate a project-local IID
// only when a job first becomes eligible, including a manual or skipped deploy.
pub(super) async fn record_eligible(db: &mut PgConnection, pipeline: i64) -> sqlx::Result<()> {
    sqlx::query(
        "WITH jobs AS MATERIALIZED (
            SELECT j.id,j.stage_index,j.environment_id,c.project_id
            FROM ci_jobs j JOIN ci_pipelines c ON c.id=j.pipeline_id
            WHERE j.pipeline_id=$1 AND NOT j.retried AND j.status<>'created'
              AND j.environment_id IS NOT NULL AND j.environment->>'action'='start'
              AND j.bridge_includes IS NULL
              AND NOT EXISTS(SELECT FROM ci_deployments d WHERE d.job_id=j.id)
         ), number AS (
            SELECT project_id,count(*) AS n FROM jobs GROUP BY project_id
         ), counter AS (
            INSERT INTO ci_deployment_counters(project_id,last_iid)
            SELECT project_id,n FROM number
            ON CONFLICT(project_id) DO UPDATE
            SET last_iid=ci_deployment_counters.last_iid+excluded.last_iid
            RETURNING project_id,last_iid
         )
         INSERT INTO ci_deployments(iid,project_id,environment_id,job_id)
         SELECT c.last_iid-n.n+row_number() OVER (ORDER BY j.stage_index,j.id),
                j.project_id,j.environment_id,j.id
         FROM jobs j JOIN number n USING(project_id) JOIN counter c USING(project_id)",
    )
    .bind(pipeline)
    .execute(db)
    .await?;
    Ok(())
}

/// Publish environment changes in the same transaction as a successful attempt.
pub(crate) async fn publish(db: &mut PgConnection, job: i64) -> sqlx::Result<()> {
    // GitLab captures the deployment event before publishing the new environment URL.
    sqlx::query("SELECT enqueue_deployment_webhook($1, true)")
        .bind(job)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "WITH job AS (
            SELECT id,environment_id,environment,finished_at,environment_auto_stop_seconds,
                environment->>'action' AS action,environment->>'auto_stop_in' IS NOT NULL AS has_timer
            FROM ci_jobs WHERE id=$1 AND status='success' AND environment_id IS NOT NULL
         ), timer AS (
            SELECT j.*,j.has_timer OR coalesce(previous.has_timer,false) AS set_timer,
                CASE WHEN j.has_timer THEN j.environment_auto_stop_seconds ELSE previous.seconds END AS seconds
            FROM job j LEFT JOIN LATERAL (
                SELECT previous.environment->>'auto_stop_in' IS NOT NULL AS has_timer,
                    previous.environment_auto_stop_seconds AS seconds
                FROM ci_deployment_details d LEFT JOIN ci_jobs previous ON previous.id=d.job_id
                WHERE j.action IN ('prepare','access') AND NOT j.has_timer
                  AND d.environment_id=j.environment_id AND d.status='success'
                ORDER BY d.finished_at DESC NULLS LAST,d.id DESC LIMIT 1
            ) previous ON true
         )
         UPDATE ci_environments e SET
            state=CASE j.action WHEN 'stop' THEN 'stopped' WHEN 'start' THEN 'available' ELSE e.state END,
            auto_stop_at=CASE
                WHEN j.action='stop' THEN NULL
                WHEN j.set_timer THEN j.finished_at+j.seconds*interval '1 second'
                ELSE e.auto_stop_at
            END,
            external_url=CASE WHEN j.action='start'
                THEN coalesce(j.environment->>'url',e.external_url) ELSE e.external_url END,
            tier=CASE WHEN j.action='start'
                THEN coalesce(j.environment->>'deployment_tier',e.tier) ELSE e.tier END,
            last_ci_job_finished_at=j.finished_at,
            last_ci_job_id=j.id,
            updated_at=clock_timestamp()
         FROM timer j WHERE e.id=j.environment_id
           AND (j.action IN ('start','stop') OR j.set_timer)
           AND (e.last_ci_job_finished_at IS NULL
                OR (e.last_ci_job_finished_at,e.last_ci_job_id)<(j.finished_at,j.id))",
    )
    .bind(job)
    .execute(db)
    .await?;
    Ok(())
}
