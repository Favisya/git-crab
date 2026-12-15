ALTER TABLE reviews ADD COLUMN imported_state text CHECK (imported_state IN ('merged','closed'));
CREATE INDEX imported_review_states ON reviews(project_id,id) WHERE imported_state IS NOT NULL;
CREATE TABLE gitlab_review_history (
    review_id uuid PRIMARY KEY REFERENCES reviews(id) ON DELETE CASCADE,
    base_sha text, start_sha text, head_sha text, merge_sha text, squash_sha text,
    closed_at timestamptz, merged_at timestamptz,
    patch bytea, commits jsonb
);
