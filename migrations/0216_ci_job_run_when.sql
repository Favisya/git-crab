ALTER TABLE ci_jobs ADD COLUMN run_when text NOT NULL DEFAULT 'on_success'
    CHECK (run_when IN ('on_success', 'on_failure', 'always'));
