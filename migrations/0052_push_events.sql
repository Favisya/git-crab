CREATE TABLE push_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    receipt uuid NOT NULL UNIQUE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username),
    created_at timestamptz NOT NULL,
    branch text NOT NULL,
    old_oid text,
    new_oid text,
    commit_count bigint NOT NULL,
    commit_title text
);
CREATE INDEX push_events_project_time ON push_events(project_id, created_at DESC, id DESC);

-- A pending push must not re-close an issue reopened after that push.
ALTER TABLE issues ADD COLUMN last_state_change timestamptz;
CREATE FUNCTION track_last_state_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.state_version <> OLD.state_version THEN
        NEW.last_state_change := clock_timestamp();
    END IF;
    RETURN NEW;
END $$;
-- Run after track_issue_state, which computes state_version.
CREATE TRIGGER track_issue_state_time BEFORE UPDATE OF is_closed,closed_at ON issues
    FOR EACH ROW EXECUTE FUNCTION track_last_state_change();
