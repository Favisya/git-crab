ALTER TABLE ci_jobs
    ADD COLUMN manual_job boolean NOT NULL DEFAULT false,
    ADD COLUMN allow_failure boolean NOT NULL DEFAULT false,
    DROP CONSTRAINT ci_jobs_status_check,
    ADD CONSTRAINT ci_jobs_status_check CHECK(status IN ('created','manual','pending','running','canceling','success','failed','skipped','canceled'));
ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_status_check,
    ADD CONSTRAINT ci_pipelines_status_check CHECK(status IN ('pending','manual','running','canceling','success','skipped','failed','canceled'));
