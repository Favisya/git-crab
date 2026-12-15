CREATE TABLE instance_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    signup_enabled boolean NOT NULL DEFAULT true,
    can_create_group boolean NOT NULL DEFAULT true,
    top_level_group_creation_enabled boolean NOT NULL DEFAULT true,
    default_projects_limit integer NOT NULL DEFAULT 100000 CHECK (default_projects_limit >= 0),
    minimum_password_length integer NOT NULL DEFAULT 8 CHECK (minimum_password_length BETWEEN 8 AND 128),
    deletion_adjourned_period integer NOT NULL DEFAULT 30 CHECK (deletion_adjourned_period BETWEEN 1 AND 90)
);
INSERT INTO instance_settings DEFAULT VALUES;

CREATE FUNCTION forge_deletion_days() RETURNS integer LANGUAGE sql STABLE AS $$
    SELECT deletion_adjourned_period FROM instance_settings
$$;
CREATE FUNCTION forge_default_projects_limit() RETURNS integer LANGUAGE sql STABLE AS $$
    SELECT default_projects_limit FROM instance_settings
$$;
CREATE FUNCTION forge_default_group_creation() RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT can_create_group FROM instance_settings
$$;
ALTER TABLE accounts
    ADD COLUMN blocked boolean NOT NULL DEFAULT false,
    ADD COLUMN projects_limit integer NOT NULL DEFAULT 100000 CHECK (projects_limit >= 0),
    ADD COLUMN can_create_group boolean NOT NULL DEFAULT true;
ALTER TABLE accounts
    ALTER COLUMN projects_limit SET DEFAULT forge_default_projects_limit(),
    ALTER COLUMN can_create_group SET DEFAULT forge_default_group_creation();

-- Only personal namespaces count against this quota. Include reservations to serialize
-- concurrent project initialization; the same path can resume its own reservation.
CREATE FUNCTION forge_personal_project_allowed(owner_name text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT NOT EXISTS (
        SELECT FROM accounts a WHERE a.username=owner_name
        AND a.projects_limit <= (SELECT count(*) FROM projects p WHERE p.owner=owner_name)
    )
$$;

-- An immutable actor snapshot and field names suffice. Never store password or token values.
CREATE TABLE instance_admin_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    actor_id bigint NOT NULL,
    actor text NOT NULL,
    subject_id bigint,
    action text NOT NULL CHECK (action IN ('created','updated','blocked_by','unblocked_by','settings')),
    fields text[] NOT NULL DEFAULT '{}',
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX instance_admin_events_subject ON instance_admin_events(subject_id,action,id DESC);

CREATE OR REPLACE VIEW authenticating_ssh_keys AS SELECT k.* FROM ssh_keys k
    WHERE NOT k.deploy AND k.usage_type IN ('auth','auth_and_signing')
    AND (k.expires_at IS NULL OR k.expires_at > clock_timestamp())
    AND EXISTS (SELECT FROM accounts a WHERE a.username=k.username AND NOT a.blocked);
