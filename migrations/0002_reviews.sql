CREATE TABLE reviews (
    id uuid PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    author text NOT NULL REFERENCES accounts(username),
    title text NOT NULL,
    source_branch text NOT NULL,
    target_branch text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX reviews_project_date ON reviews(project_id,created_at DESC);
CREATE TABLE review_comments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    review_id uuid NOT NULL REFERENCES reviews(id),
    author text NOT NULL REFERENCES accounts(username),
    body text NOT NULL
);
CREATE INDEX review_comments_by_review ON review_comments(review_id,id);
