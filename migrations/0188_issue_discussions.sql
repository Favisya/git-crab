ALTER TABLE issue_notes ADD COLUMN thread_id text
    CHECK (thread_id ~ '^[0-9a-f]{40}$');

-- An individual note keeps the same ID when the first reply turns it into a thread.
CREATE FUNCTION forge_issue_discussion_id(issue bigint, note bigint) RETURNS text
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT left(encode(sha256(int8send(issue) || int8send(note)), 'hex'), 40)
$$;

CREATE INDEX issue_notes_by_discussion ON issue_notes(
    issue_id, (coalesce(thread_id, forge_issue_discussion_id(issue_id, id))), id
);

CREATE VIEW issue_discussion_notes AS
SELECT n.*, coalesce(n.thread_id, forge_issue_discussion_id(n.issue_id, n.id)) AS discussion_id
FROM issue_notes n;
