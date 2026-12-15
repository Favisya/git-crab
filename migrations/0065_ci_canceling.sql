ALTER TABLE ci_jobs DROP CONSTRAINT ci_jobs_status_check,
    ADD CONSTRAINT ci_jobs_status_check CHECK(status IN ('created','pending','running','canceling','success','failed','skipped','canceled')),
    ADD COLUMN graceful_cancel boolean NOT NULL DEFAULT false;
ALTER TABLE ci_pipelines DROP CONSTRAINT ci_pipelines_status_check,
    ADD CONSTRAINT ci_pipelines_status_check CHECK(status IN ('pending','running','canceling','success','failed','canceled'));
