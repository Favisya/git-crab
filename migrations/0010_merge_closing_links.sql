CREATE TABLE merge_closing_links (
    review_id uuid NOT NULL REFERENCES reviews(id),
    issue_id bigint NOT NULL REFERENCES issues(id),
    PRIMARY KEY (review_id, issue_id)
);
