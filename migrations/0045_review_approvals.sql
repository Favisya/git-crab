CREATE TABLE review_approvals (
    review_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username),
    head_sha text NOT NULL CHECK (head_sha ~ '^[0-9a-f]{40}$'),
    approved_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (review_id, username)
);
CREATE INDEX review_approvals_by_head ON review_approvals(review_id, head_sha);
