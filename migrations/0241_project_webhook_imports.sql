CREATE TABLE gitlab_project_webhook_imports (
    source_instance text NOT NULL,
    source_project bigint NOT NULL CHECK (source_project > 0),
    source_id bigint NOT NULL CHECK (source_id > 0),
    target_project uuid REFERENCES projects(id) ON DELETE SET NULL,
    target_hook bigint UNIQUE REFERENCES project_webhooks(id) ON DELETE SET NULL,
    snapshot_sha256 bytea NOT NULL CHECK (octet_length(snapshot_sha256) = 32),
    PRIMARY KEY (source_instance, source_id)
);
CREATE INDEX gitlab_project_webhook_imports_project
    ON gitlab_project_webhook_imports(target_project);
