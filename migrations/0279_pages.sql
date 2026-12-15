ALTER TABLE projects
    ADD COLUMN pages_access_level text NOT NULL DEFAULT 'private'
        CHECK (pages_access_level IN ('disabled','private','enabled','public')),
    ADD COLUMN pages_unique_domain_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN pages_suffix text NOT NULL DEFAULT left(replace(gen_random_uuid()::text,'-',''),12) UNIQUE,
    ADD COLUMN pages_https_only boolean NOT NULL DEFAULT false;
UPDATE projects SET pages_access_level='enabled' WHERE visibility='public';

-- NULL means an ordinary job. An empty string uses the implicit public/ directory.
ALTER TABLE ci_jobs ADD COLUMN pages_publish text;

-- A deployment survives pipeline, job and artifact cleanup. Pending rows contain
-- the immutable upload. The worker keeps only files beneath the publish root.
CREATE TABLE pages_deployments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    job_id bigint NOT NULL UNIQUE,
    pipeline_id bigint NOT NULL,
    actor text NOT NULL,
    root_directory text,
    created_at timestamptz NOT NULL DEFAULT now(),
    status text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending','active','stopped','failed')),
    archive bytea,
    delete_at timestamptz,
    CHECK ((status = 'stopped') = (delete_at IS NOT NULL))
);
CREATE INDEX pages_history ON pages_deployments(project_id,id DESC);
CREATE UNIQUE INDEX pages_active ON pages_deployments(project_id) WHERE status = 'active';
CREATE INDEX pages_pending ON pages_deployments(id) WHERE status = 'pending';
CREATE INDEX pages_purge ON pages_deployments(delete_at) WHERE delete_at IS NOT NULL;
CREATE TABLE pages_files (
    deployment_id bigint NOT NULL REFERENCES pages_deployments(id) ON DELETE CASCADE,
    path text NOT NULL,
    data bytea NOT NULL,
    PRIMARY KEY (deployment_id,path)
);

-- Never send a Forge login cookie to user-controlled content.
CREATE TABLE pages_sessions (
    digest bytea PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    session_digest bytea NOT NULL REFERENCES browser_sessions(digest) ON DELETE CASCADE,
    ticket boolean NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX pages_sessions_expiry ON pages_sessions(expires_at);
CREATE INDEX pages_sessions_project ON pages_sessions(project_id);
CREATE INDEX pages_sessions_login ON pages_sessions(session_digest);
