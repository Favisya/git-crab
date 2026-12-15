ALTER TABLE ci_jobs
    ADD COLUMN artifact_annotations_paths text[] NOT NULL DEFAULT '{}',
    ADD COLUMN job_annotations jsonb NOT NULL DEFAULT '[]'
        CHECK (jsonb_typeof(job_annotations) = 'array');

ALTER TABLE ci_job_artifacts
    DROP CONSTRAINT ci_job_artifacts_file_type_check,
    ADD CONSTRAINT ci_job_artifacts_file_type_check
        CHECK (file_type IN ('archive', 'junit', 'dotenv', 'codequality', 'cobertura', 'jacoco', 'annotations'));
