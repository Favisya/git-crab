CREATE FUNCTION forge_discussion_id() RETURNS text LANGUAGE sql VOLATILE AS $$
    SELECT left(encode(sha256(uuid_send(gen_random_uuid())), 'hex'), 40)
$$;
CREATE TABLE review_threads (
    review_id uuid NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    id text NOT NULL DEFAULT forge_discussion_id() CHECK (id ~ '^[0-9a-f]{40}$'),
    imported boolean NOT NULL DEFAULT false,
    resolved_at timestamptz,
    resolved_by text REFERENCES accounts(username),
    CHECK (resolved_at IS NOT NULL OR resolved_by IS NULL),
    PRIMARY KEY(review_id,id)
);
ALTER TABLE review_comments ADD COLUMN thread_id text, ADD COLUMN position jsonb,
    ADD COLUMN original_position jsonb,
    ADD FOREIGN KEY(review_id,thread_id) REFERENCES review_threads(review_id,id),
    ADD CHECK(position IS NULL OR thread_id IS NOT NULL);
CREATE INDEX review_comments_by_thread ON review_comments(review_id,thread_id,id);
ALTER TABLE gitlab_review_note_imports ADD COLUMN fingerprint bytea;
CREATE VIEW review_comment_details AS SELECT c.*,
    coalesce(c.thread_id,left(encode(sha256(uuid_send(c.review_id)||int8send(c.id)),'hex'),40)) AS discussion_id,
    jsonb_strip_nulls(jsonb_build_object('type',CASE WHEN c.position IS NOT NULL THEN 'DiffNote'
        WHEN c.thread_id IS NOT NULL THEN 'DiscussionNote' END))
    || jsonb_build_object('resolvable',c.thread_id IS NOT NULL)
    || CASE WHEN c.thread_id IS NULL THEN '{}'::jsonb ELSE jsonb_build_object(
        'resolved',t.resolved_at IS NOT NULL,'resolved_at',t.resolved_at,
        'resolved_by',CASE WHEN a.username IS NOT NULL THEN jsonb_build_object(
            'id',a.api_id,'username',a.username,'name',a.username) END) END
    || CASE WHEN c.position IS NULL THEN '{}'::jsonb ELSE jsonb_build_object('position',c.position) END AS attributes
FROM review_comments c LEFT JOIN review_threads t ON (t.review_id,t.id)=(c.review_id,c.thread_id)
LEFT JOIN accounts a ON a.username=t.resolved_by;
