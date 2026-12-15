-- Historical exports can carry a closed state without recording a time or actor.
ALTER TABLE issues ADD COLUMN is_closed boolean NOT NULL DEFAULT false, ADD COLUMN due_date date;
UPDATE issues SET is_closed=true WHERE closed_at IS NOT NULL;
ALTER TABLE issues DROP CONSTRAINT issues_check,
    ADD CHECK (is_closed OR (closed_at IS NULL AND closed_by IS NULL));

DROP TRIGGER track_issue_state ON issues;
CREATE OR REPLACE FUNCTION bump_issue_state_version() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- Existing writers can still close/reopen by changing the timestamp.
    IF OLD.is_closed = NEW.is_closed AND (OLD.closed_at IS NULL) <> (NEW.closed_at IS NULL) THEN
        NEW.is_closed := NEW.closed_at IS NOT NULL;
    END IF;
    IF OLD.is_closed <> NEW.is_closed THEN
        NEW.state_version := OLD.state_version + 1;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER track_issue_state BEFORE UPDATE OF is_closed,closed_at ON issues
    FOR EACH ROW EXECUTE FUNCTION bump_issue_state_version();

CREATE OR REPLACE VIEW issue_details AS SELECT a.*,i.milestone_id,m.title AS milestone_title,m.data AS milestone,
    i.is_closed,i.due_date FROM assigned_issues a JOIN issues i ON i.id=a.id
    LEFT JOIN milestone_details m ON m.id=i.milestone_id;
