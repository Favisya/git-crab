-- Keep migration receipts independently of project_forks so replay preserves a later unlink.
CREATE TABLE gitlab_fork_imports (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    parent_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_child bigint NOT NULL CHECK (source_child > 0),
    source_parent bigint NOT NULL CHECK (source_parent > 0),
    CHECK (project_id <> parent_id AND source_child <> source_parent)
);
