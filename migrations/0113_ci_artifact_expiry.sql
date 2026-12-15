ALTER TABLE ci_jobs
    ADD COLUMN artifact_expire_in text,
    ADD COLUMN artifacts_expire_at timestamptz;

ALTER TABLE ci_job_artifacts ADD COLUMN expires_at timestamptz;
CREATE INDEX ci_artifacts_expiry ON ci_job_artifacts(expires_at, job_id)
    WHERE expires_at IS NOT NULL;
CREATE INDEX ci_pipelines_artifact_ref ON ci_pipelines(project_id, branch, tag, id DESC)
    WHERE child_depth = 0;
