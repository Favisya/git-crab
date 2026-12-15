ALTER TABLE issues ADD COLUMN time_estimate integer NOT NULL DEFAULT 0 CHECK (time_estimate >= 0);
ALTER TABLE reviews ADD COLUMN time_estimate integer NOT NULL DEFAULT 0 CHECK (time_estimate >= 0);

CREATE TABLE timelogs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint REFERENCES issues(id) ON DELETE CASCADE,
    review_id uuid REFERENCES reviews(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username),
    time_spent integer NOT NULL,
    spent_at timestamptz NOT NULL DEFAULT now(),
    summary varchar(255),
    CHECK (num_nonnulls(issue_id, review_id) = 1)
);

CREATE INDEX timelogs_by_issue ON timelogs(issue_id, id) WHERE issue_id IS NOT NULL;
CREATE INDEX timelogs_by_review ON timelogs(review_id, id) WHERE review_id IS NOT NULL;
