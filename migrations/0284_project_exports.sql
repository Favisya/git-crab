CREATE TABLE project_exports (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    requested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    description text,
    excluded text[] NOT NULL,
    state text NOT NULL DEFAULT 'queued' CHECK (state IN ('queued','started','failed','finished')),
    completed_at timestamptz,
    archive bytea,
    PRIMARY KEY(project_id, actor),
    CHECK ((state = 'finished') = (archive IS NOT NULL)),
    CHECK ((state IN ('finished','failed')) = (completed_at IS NOT NULL))
);
CREATE INDEX project_export_queue ON project_exports(requested_at) WHERE completed_at IS NULL;
CREATE INDEX project_export_expiry ON project_exports(completed_at) WHERE completed_at IS NOT NULL;

CREATE TABLE project_export_requests (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    download boolean NOT NULL,
    requested_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX project_export_requests_actor ON project_export_requests(actor,requested_at);
CREATE INDEX project_export_requests_expiry ON project_export_requests(requested_at);
