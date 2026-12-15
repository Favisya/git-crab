CREATE TABLE review_comment_drafts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    review_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    author text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 4096),
    discussion_id text CHECK (discussion_id ~ '^[0-9a-f]{40}$'),
    position jsonb CHECK (position IS NULL OR jsonb_typeof(position) = 'object'),
    start_thread boolean NOT NULL DEFAULT false,
    resolve_discussion boolean NOT NULL DEFAULT false,
    CHECK (NOT resolve_discussion OR discussion_id IS NOT NULL)
);
CREATE INDEX review_comment_drafts_by_author ON review_comment_drafts (review_id, author, id);
