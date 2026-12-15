CREATE TABLE gitlab_milestone_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL,
    source_milestone bigint NOT NULL,
    milestone_id bigint REFERENCES project_milestones(id) ON DELETE SET NULL,
    fingerprint bytea NOT NULL,
    PRIMARY KEY(target_project,source_project,source_milestone)
);
