CREATE TABLE review_diff_versions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    review_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    event_id uuid NOT NULL,
    base_commit_sha text NOT NULL,
    start_commit_sha text NOT NULL,
    head_commit_sha text NOT NULL,
    created_at timestamptz NOT NULL,
    UNIQUE (review_id, event_id)
);

CREATE INDEX review_diff_versions_history
    ON review_diff_versions (review_id, created_at DESC, id DESC);
