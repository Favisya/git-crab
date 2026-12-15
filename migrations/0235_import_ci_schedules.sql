CREATE TABLE gitlab_ci_schedule_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_instance text NOT NULL,
    source_project bigint NOT NULL CHECK (source_project > 0),
    source_schedule bigint NOT NULL CHECK (source_schedule > 0),
    source_active boolean NOT NULL,
    schedule_id bigint UNIQUE REFERENCES ci_pipeline_schedules(id) ON DELETE SET NULL,
    encrypted_fingerprint bytea NOT NULL,
    PRIMARY KEY (target_project, source_instance, source_project, source_schedule)
);
