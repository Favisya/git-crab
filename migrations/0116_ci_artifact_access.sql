ALTER TABLE ci_jobs ADD COLUMN artifact_access smallint NOT NULL DEFAULT 0
    CHECK (artifact_access IN (0,30,40,100));
