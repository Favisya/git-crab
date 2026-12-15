ALTER TABLE ci_jobs
    ADD COLUMN artifact_coverage_format text,
    ADD COLUMN artifact_coverage_path text,
    ADD CONSTRAINT ci_jobs_coverage_report_pair CHECK (
        (artifact_coverage_format IS NULL AND artifact_coverage_path IS NULL)
        OR (artifact_coverage_format IS NOT NULL AND artifact_coverage_path IS NOT NULL
            AND artifact_coverage_format IN ('cobertura', 'jacoco'))
    );

ALTER TABLE ci_job_artifacts
    DROP CONSTRAINT ci_job_artifacts_file_type_check,
    ADD CONSTRAINT ci_job_artifacts_file_type_check
        CHECK (file_type IN ('archive', 'junit', 'dotenv', 'codequality', 'cobertura', 'jacoco'));
