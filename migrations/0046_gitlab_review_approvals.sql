-- CE exports the reviewer and timestamp but omits the reviewed commit.
CREATE TABLE gitlab_review_approvals (
    review_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    source_user bigint NOT NULL CHECK (source_user > 0),
    username text NOT NULL REFERENCES accounts(username),
    approved_at timestamptz NOT NULL,
    PRIMARY KEY (review_id, source_user),
    UNIQUE (review_id, username)
);
