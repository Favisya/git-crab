CREATE TABLE gitlab_review_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL,
    source_review bigint NOT NULL,
    review_id uuid REFERENCES reviews(id) ON DELETE SET NULL,
    source_updated_at timestamptz NOT NULL,
    fingerprint bytea NOT NULL,
    PRIMARY KEY(target_project,source_project,source_review)
);
CREATE TABLE gitlab_review_note_imports (
    target_project uuid NOT NULL,
    source_project bigint NOT NULL,
    source_review bigint NOT NULL,
    source_note bigint NOT NULL,
    comment_id bigint REFERENCES review_comments(id) ON DELETE SET NULL,
    FOREIGN KEY(target_project,source_project,source_review)
        REFERENCES gitlab_review_imports(target_project,source_project,source_review) ON DELETE CASCADE,
    PRIMARY KEY(target_project,source_project,source_note)
);
