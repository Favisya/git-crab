DROP INDEX ci_environments_auto_stoppable;
CREATE INDEX ci_environments_auto_stoppable
    ON ci_environments (auto_stop_at, id)
    WHERE state='available' AND auto_stop_at IS NOT NULL;

CREATE VIEW ci_environment_stop_jobs AS
SELECT DISTINCT e.id AS environment_id, stop.id AS job_id, p.id AS pipeline_id,
    p.branch, p.tag, coalesce(stop.retry_actor,p.actor) AS actor
FROM ci_environments e
JOIN LATERAL (
    SELECT job.pipeline_id
    FROM ci_deployments d JOIN ci_jobs job ON job.id=d.job_id
    WHERE d.environment_id=e.id AND job.status IN ('success','failed','canceled')
    ORDER BY job.finished_at DESC NULLS LAST,job.id DESC LIMIT 1
) recent ON true
JOIN ci_pipelines p ON p.id=recent.pipeline_id AND p.project_id=e.project_id
JOIN ci_jobs stop ON stop.pipeline_id=p.id AND stop.environment_id=e.id
    AND stop.status='manual' AND NOT stop.retried AND stop.environment->>'action'='stop'
WHERE EXISTS (
    SELECT FROM ci_deployments d JOIN ci_jobs deploy ON deploy.id=d.job_id
    WHERE d.environment_id=e.id AND deploy.pipeline_id=p.id AND NOT deploy.retried
      AND deploy.status IN ('success','failed','canceled') AND deploy.environment->>'on_stop'=stop.name
);
