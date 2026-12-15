CREATE TABLE project_releases (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tag_name text NOT NULL,
    name text NOT NULL,
    description text NOT NULL,
    author text NOT NULL REFERENCES accounts(username),
    commit_sha text NOT NULL CHECK(commit_sha ~ '^[0-9a-f]{40}$'),
    released_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(project_id,tag_name)
);
CREATE INDEX releases_by_date ON project_releases(project_id,released_at DESC,tag_name);
CREATE TABLE release_pin_journal (
    release_id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE
);
