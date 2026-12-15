CREATE TABLE review_awards (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    review_id bigint NOT NULL REFERENCES reviews(api_id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(review_id, username, name)
);
CREATE INDEX review_awards_by_review ON review_awards(review_id, id);
