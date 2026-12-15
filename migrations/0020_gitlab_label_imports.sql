CREATE TABLE gitlab_label_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL,
    source_label bigint NOT NULL,
    label_id bigint REFERENCES project_labels(id) ON DELETE SET NULL,
    fingerprint bytea NOT NULL,
    PRIMARY KEY(target_project,source_project,source_label)
);
