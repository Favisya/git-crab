CREATE TABLE project_forks (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    parent_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    creator text NOT NULL REFERENCES accounts(username),
    selected_branch text,
    copied_repository boolean NOT NULL DEFAULT true,
    CHECK (project_id <> parent_id)
);
CREATE INDEX project_forks_parent ON project_forks(parent_id, project_id);
