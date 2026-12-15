ALTER TABLE ci_jobs
    ADD COLUMN delayed_seconds double precision CHECK (delayed_seconds > 0 AND delayed_seconds <= 604800),
    ADD COLUMN scheduled_at timestamptz,
    ADD COLUMN scheduled_retry_at timestamptz,
    ADD COLUMN scheduled_denials smallint NOT NULL DEFAULT 0 CHECK (scheduled_denials BETWEEN 0 AND 4),
    DROP CONSTRAINT ci_jobs_status_check,
    ADD CONSTRAINT ci_jobs_status_check CHECK (status IN ('created','manual','scheduled','pending','running','canceling','success','failed','skipped','canceled')),
    ADD CONSTRAINT ci_jobs_scheduled_at_check CHECK ((status='scheduled') = (scheduled_at IS NOT NULL)),
    ADD CONSTRAINT ci_jobs_scheduled_retry_check CHECK (status='scheduled' OR (scheduled_retry_at IS NULL AND scheduled_denials=0));

ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_status_check,
    ADD CONSTRAINT ci_pipelines_status_check CHECK (status IN ('pending','manual','scheduled','running','canceling','success','skipped','failed','canceled'));

CREATE INDEX ci_jobs_scheduled ON ci_jobs(coalesce(scheduled_retry_at,scheduled_at),pipeline_id)
    WHERE status='scheduled' AND NOT retried AND scheduled_denials<4;
