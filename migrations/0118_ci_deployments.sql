ALTER TABLE ci_jobs ADD COLUMN environment_id bigint
    REFERENCES ci_environments(id) ON DELETE SET NULL;
CREATE INDEX ci_jobs_environment ON ci_jobs (environment_id) WHERE environment_id IS NOT NULL;

ALTER TABLE ci_environments
    ADD COLUMN last_ci_job_finished_at timestamptz,
    ADD COLUMN last_ci_job_id bigint;

CREATE TABLE ci_deployment_counters (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    last_iid bigint NOT NULL
);

CREATE TABLE ci_deployments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    iid bigint NOT NULL,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    environment_id bigint NOT NULL REFERENCES ci_environments(id) ON DELETE CASCADE,
    job_id bigint NOT NULL UNIQUE REFERENCES ci_jobs(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE (project_id, iid)
);
CREATE INDEX ci_deployments_environment ON ci_deployments (environment_id, id);
CREATE INDEX ci_deployments_project ON ci_deployments (project_id, id);

-- Keep the deployment status and timestamps consistent with the current attempt.
-- A job that is canceling still has a running deployment (CE has no canceling deployment).
CREATE VIEW ci_deployment_details AS
SELECT d.id, d.iid, d.project_id, d.environment_id, d.job_id, c.branch AS ref, c.sha, d.created_at,
    greatest(d.created_at, j.finished_at, j.started_at, j.pending_at) AS updated_at,
    j.finished_at,
    coalesce(j.retry_actor, c.actor) AS actor,
    CASE j.status
        WHEN 'manual' THEN 'blocked'
        WHEN 'pending' THEN 'created'
        WHEN 'canceling' THEN 'running'
        ELSE j.status
    END AS status
FROM ci_deployments d JOIN ci_jobs j ON j.id=d.job_id JOIN ci_pipelines c ON c.id=j.pipeline_id;
