ALTER TABLE ci_jobs
    ADD COLUMN artifact_junit_paths text[] NOT NULL DEFAULT '{}',
    ADD COLUMN artifact_codequality_paths text[] NOT NULL DEFAULT '{}',
    ADD COLUMN artifact_when text NOT NULL DEFAULT 'on_success'
        CHECK (artifact_when IN ('on_success', 'on_failure', 'always'));

ALTER TABLE ci_job_artifacts
    ADD COLUMN file_type text NOT NULL DEFAULT 'archive'
        CHECK (file_type IN ('archive', 'junit', 'dotenv', 'codequality')),
    DROP CONSTRAINT ci_job_artifacts_pkey,
    ADD PRIMARY KEY (job_id, file_type);
