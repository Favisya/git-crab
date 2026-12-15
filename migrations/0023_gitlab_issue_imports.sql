CREATE TABLE gitlab_issue_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL,
    source_issue bigint NOT NULL,
    issue_id bigint REFERENCES issues(id) ON DELETE SET NULL,
    fingerprint bytea NOT NULL,
    PRIMARY KEY(target_project,source_project,source_issue)
);
CREATE TABLE gitlab_issue_note_imports (
    target_project uuid NOT NULL,
    source_project bigint NOT NULL,
    source_issue bigint NOT NULL,
    source_note bigint NOT NULL,
    note_id bigint REFERENCES issue_notes(id) ON DELETE SET NULL,
    FOREIGN KEY(target_project, source_project, source_issue)
        REFERENCES gitlab_issue_imports(target_project, source_project, source_issue) ON DELETE CASCADE,
    PRIMARY KEY(target_project, source_project, source_note)
);
