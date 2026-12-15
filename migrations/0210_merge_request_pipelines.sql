ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_source_check,
    ADD CONSTRAINT ci_pipelines_source_check
        CHECK (source IN ('push','api','web','schedule','parent_pipeline','trigger','pipeline','merge_request_event')),
    ADD COLUMN merge_request_id uuid REFERENCES reviews(id) ON DELETE SET NULL,
    ADD COLUMN merge_request_ref text,
    ADD COLUMN merge_request_variables jsonb,
    ADD COLUMN open_merge_requests text;

CREATE INDEX ci_pipelines_merge_request ON ci_pipelines (merge_request_id, id DESC)
    WHERE merge_request_id IS NOT NULL;

CREATE TABLE ci_merge_request_pipeline_requests (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    target_project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    merge_request_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    branch text NOT NULL,
    sha text NOT NULL,
    payload bytea,
    visible_in_merge_request boolean NOT NULL,
    user_initiated boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at timestamptz,
    pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    error text
);

CREATE INDEX ci_merge_request_pipeline_requests_waiting
    ON ci_merge_request_pipeline_requests (created_at,id) WHERE finished_at IS NULL;
CREATE INDEX ci_merge_request_pipeline_requests_review
    ON ci_merge_request_pipeline_requests (merge_request_id,created_at DESC);
