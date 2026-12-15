ALTER TABLE ci_jobs ADD COLUMN timeout_seconds integer
    CHECK (timeout_seconds > 0 AND timeout_seconds < 2629746);
