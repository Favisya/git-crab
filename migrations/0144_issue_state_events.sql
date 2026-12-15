CREATE TABLE issue_state_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    author text NOT NULL REFERENCES accounts(username),
    state text NOT NULL CHECK (state IN ('closed', 'reopened')),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX issue_state_events_by_issue ON issue_state_events(issue_id, id);

-- State events are displayed as synthetic notes, separate from ordinary REST notes.
CREATE VIEW issue_activity AS
    SELECT id,issue_id,author,body,created_at,updated_at,false AS system FROM issue_notes
    UNION ALL
    SELECT -id,issue_id,author,state,created_at,created_at,true FROM issue_state_events;
