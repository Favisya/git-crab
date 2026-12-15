CREATE TABLE membership_invitations (
    group_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    project_id uuid REFERENCES projects(id) ON DELETE CASCADE,
    invite_email text NOT NULL,
    token_digest bytea NOT NULL UNIQUE,
    invited_by text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    access_level integer NOT NULL CHECK (access_level IN (10, 20, 30, 40, 50)),
    expires_at date,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK ((group_id IS NULL) <> (project_id IS NULL)),
    CHECK (project_id IS NULL OR access_level < 50),
    UNIQUE NULLS NOT DISTINCT (group_id, project_id, invite_email)
);
