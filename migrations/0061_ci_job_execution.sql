ALTER TABLE ci_jobs ADD COLUMN runner_id bigint REFERENCES ci_project_runners(id) ON DELETE SET NULL,
    ADD COLUMN manager_system_id text,
    ADD COLUMN job_token_digest bytea,
    ADD COLUMN deadline_at timestamptz,
    ADD COLUMN failure_reason text,
    ADD COLUMN trace bytea NOT NULL DEFAULT ''::bytea;
CREATE UNIQUE INDEX ci_jobs_tokens ON ci_jobs(job_token_digest) WHERE job_token_digest IS NOT NULL;
CREATE INDEX ci_jobs_deadlines ON ci_jobs(deadline_at) WHERE status='running';
CREATE INDEX ci_jobs_running_runner ON ci_jobs(runner_id) WHERE status='running';
