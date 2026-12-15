ALTER TABLE issue_state_events ADD COLUMN gitlab_source_id bigint
    CHECK (gitlab_source_id > 0);

CREATE UNIQUE INDEX issue_state_events_source_by_issue
    ON issue_state_events(issue_id, gitlab_source_id)
    WHERE gitlab_source_id IS NOT NULL;
