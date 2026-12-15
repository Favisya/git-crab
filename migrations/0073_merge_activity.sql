-- Share the project event ID namespace with existing push events.
CREATE TABLE review_activity (
    id bigint PRIMARY KEY DEFAULT nextval('push_events_id_seq'),
    review_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    action text NOT NULL CHECK(action IN ('opened','accepted')),
    actor text NOT NULL REFERENCES accounts(username),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(review_id,action)
);
ALTER TABLE merge_issue_jobs ADD COLUMN prepared_at timestamptz NOT NULL DEFAULT clock_timestamp();
