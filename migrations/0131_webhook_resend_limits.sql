CREATE TABLE project_webhook_resend_limits (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    window_started timestamptz NOT NULL DEFAULT clock_timestamp(),
    attempts smallint NOT NULL DEFAULT 1 CHECK (attempts BETWEEN 1 AND 5),
    PRIMARY KEY (project_id, actor)
);

CREATE INDEX project_webhook_resend_limits_expiry ON project_webhook_resend_limits(window_started);
