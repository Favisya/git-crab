CREATE TABLE project_webhook_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    hook_id bigint NOT NULL REFERENCES project_webhooks(id) ON DELETE CASCADE,
    url text NOT NULL,
    trigger text NOT NULL,
    request_headers jsonb NOT NULL,
    request_data jsonb NOT NULL,
    response_headers jsonb NOT NULL,
    response_body text NOT NULL,
    execution_duration double precision NOT NULL,
    response_status text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE INDEX project_webhook_events_history ON project_webhook_events(hook_id, created_at DESC, id DESC);
CREATE INDEX project_webhook_events_expiry ON project_webhook_events(created_at, id);
