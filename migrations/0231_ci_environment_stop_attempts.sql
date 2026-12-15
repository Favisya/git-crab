CREATE OR REPLACE VIEW ci_environment_stop_jobs AS
SELECT DISTINCT e.id AS environment_id, stop.id AS job_id, p.id AS pipeline_id,
    p.branch, p.tag, coalesce(stop.retry_actor,p.actor) AS actor
FROM ci_environments e
JOIN LATERAL (
    SELECT d.job_id
    FROM ci_deployment_details d
    WHERE d.environment_id=e.id AND d.project_id=e.project_id
      AND d.status IN ('success','failed','canceled')
    ORDER BY d.finished_at DESC NULLS LAST,d.id DESC LIMIT 1
) recent ON true
JOIN ci_jobs latest ON latest.id=recent.job_id
JOIN ci_pipelines p ON p.id=latest.pipeline_id AND p.project_id=e.project_id
JOIN ci_jobs stop ON stop.pipeline_id=p.id AND stop.environment_id=e.id
    AND stop.manual_job AND NOT stop.retried AND stop.environment->>'action'='stop'
    AND stop.status IN ('manual','success','failed','canceled','skipped')
WHERE EXISTS (
    SELECT FROM ci_deployment_details d JOIN ci_jobs deploy ON deploy.id=d.job_id
    WHERE d.environment_id=e.id AND d.project_id=e.project_id AND deploy.pipeline_id=p.id
      AND NOT deploy.retried AND d.status IN ('success','failed','canceled')
      AND deploy.environment->>'on_stop'=stop.name
);
