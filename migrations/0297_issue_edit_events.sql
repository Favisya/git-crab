-- Issue title and description changes are system notes, not mutable comments.
-- Share the note sequence so a system note can never address a real comment.
CREATE TABLE issue_edit_events (
    id bigint PRIMARY KEY DEFAULT nextval('issue_notes_id_seq'),
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    author text NOT NULL REFERENCES accounts(username),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    old_title text,
    new_title text,
    -- For a description change keep neither the old nor the new description.
    CHECK ((old_title IS NULL AND new_title IS NULL)
        OR (old_title IS NOT NULL AND new_title IS NOT NULL AND old_title <> new_title))
);
CREATE INDEX issue_edit_events_by_issue ON issue_edit_events(issue_id,id);

CREATE OR REPLACE VIEW issue_activity AS
SELECT n.id,n.issue_id,n.author,n.body,n.created_at,n.updated_at,false AS system,n.internal,n.discussion_id,
       CASE WHEN n.thread_id IS NULL THEN n.id ELSE (
           SELECT r.id FROM issue_discussion_notes r
           WHERE r.issue_id=n.issue_id AND r.discussion_id=n.discussion_id AND r.internal=n.internal
           ORDER BY r.id LIMIT 1
       ) END AS discussion_root_id
FROM issue_discussion_notes n
UNION ALL
SELECT -id,issue_id,author,state,created_at,created_at,true,false,NULL::text,NULL::bigint FROM issue_state_events
UNION ALL
SELECT id,issue_id,author,coalesce('changed title from ' || old_title || ' to ' || new_title,
                                 'changed the description'),
       created_at,created_at,true,false,forge_issue_discussion_id(issue_id,id),NULL::bigint
FROM issue_edit_events;
