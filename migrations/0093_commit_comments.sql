CREATE TABLE commit_comments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    commit_sha text NOT NULL CHECK (commit_sha ~ '^[0-9a-f]{40}$'),
    author text NOT NULL REFERENCES accounts(username),
    body text NOT NULL,
    path text,
    line integer,
    line_type text,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK ((path IS NULL AND line IS NULL AND line_type IS NULL)
        OR (path IS NOT NULL AND line IS NOT NULL AND line > 0
            AND line_type IS NOT NULL AND line_type IN ('old', 'new')))
);
CREATE INDEX commit_comments_by_commit ON commit_comments(project_id,commit_sha,created_at,id);
