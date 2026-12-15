ALTER TABLE project_releases ALTER COLUMN author DROP NOT NULL;
CREATE TABLE gitlab_release_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL,
    source_tag text NOT NULL,
    release_id uuid REFERENCES project_releases(id) ON DELETE SET NULL,
    fingerprint bytea NOT NULL,
    PRIMARY KEY(target_project,source_project,source_tag)
);
