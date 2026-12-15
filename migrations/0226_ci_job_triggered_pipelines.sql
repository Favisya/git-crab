CREATE TABLE ci_job_triggered_pipelines (
    pipeline_id bigint PRIMARY KEY REFERENCES ci_pipelines(id) ON DELETE CASCADE,
    source_job_id bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE
);

CREATE INDEX ci_job_triggered_pipelines_source ON ci_job_triggered_pipelines(source_job_id,pipeline_id);
