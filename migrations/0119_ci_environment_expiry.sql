ALTER TABLE ci_jobs ADD COLUMN environment_auto_stop_seconds double precision
    CHECK (environment_auto_stop_seconds > 0 AND environment_auto_stop_seconds <= 31557600000);

CREATE INDEX ci_environments_auto_stoppable
    ON ci_environments (auto_stop_at, id)
    WHERE state='available' AND auto_stop_setting='always' AND auto_stop_at IS NOT NULL;
