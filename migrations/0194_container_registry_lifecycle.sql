ALTER TABLE projects ADD COLUMN container_registry_access_level text NOT NULL DEFAULT 'enabled'
    CHECK (container_registry_access_level IN ('disabled', 'private', 'enabled'));

CREATE TABLE container_registry_tag_rules (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    tag_name_pattern text NOT NULL CHECK (char_length(tag_name_pattern) BETWEEN 1 AND 100),
    minimum_access_level_for_push smallint NOT NULL CHECK (minimum_access_level_for_push IN (40, 50, 60)),
    minimum_access_level_for_delete smallint NOT NULL CHECK (minimum_access_level_for_delete IN (40, 50, 60)),
    UNIQUE (project_id, tag_name_pattern)
);

CREATE TABLE container_registry_expiration_policies (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    settings jsonb NOT NULL,
    next_run_at timestamptz NOT NULL
);
CREATE INDEX container_registry_expiration_due ON container_registry_expiration_policies(next_run_at)
    WHERE settings->'enabled' = 'true'::jsonb;

ALTER TABLE container_registry_repositories ADD COLUMN cleanup_requested_at timestamptz;
CREATE TABLE container_registry_cleanups (
    repository_id bigint PRIMARY KEY REFERENCES container_registry_repositories(id) ON DELETE CASCADE,
    actor text REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    parameters jsonb NOT NULL,
    run_at timestamptz NOT NULL DEFAULT now(),
    -- The scheduled worker checks that the policy snapshot is still active.
    scheduled boolean NOT NULL
);
CREATE INDEX container_registry_cleanup_due ON container_registry_cleanups(run_at);
