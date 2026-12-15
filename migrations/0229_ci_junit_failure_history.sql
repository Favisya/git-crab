CREATE TABLE ci_junit_history_queue (
    pipeline_id bigint PRIMARY KEY REFERENCES ci_pipelines(id) ON DELETE CASCADE
);

CREATE TABLE ci_junit_failures (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    job_id bigint NOT NULL REFERENCES ci_jobs(id) ON DELETE CASCADE,
    test_key bytea NOT NULL CHECK (octet_length(test_key)=32),
    failed_at timestamptz NOT NULL,
    PRIMARY KEY (job_id,test_key)
);

CREATE INDEX ci_junit_failures_lookup ON ci_junit_failures(project_id,test_key,failed_at);
CREATE INDEX ci_junit_failures_expiry ON ci_junit_failures(failed_at,job_id,test_key);

INSERT INTO ci_junit_history_queue(pipeline_id)
SELECT DISTINCT c.id FROM ci_job_artifacts a
JOIN ci_jobs j ON j.id=a.job_id
JOIN ci_pipelines c ON c.id=j.pipeline_id
JOIN projects p ON p.id=c.project_id
WHERE a.file_type='junit' AND j.status='failed' AND NOT j.retried
  AND j.finished_at>=now()-interval '14 days'
  AND NOT c.tag AND c.branch=p.default_branch
  AND c.status IN ('success','failed','canceled','skipped','manual');
