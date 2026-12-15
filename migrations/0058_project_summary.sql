ALTER TABLE projects ADD COLUMN created_at timestamptz, ADD COLUMN last_activity_at timestamptz,
    ADD COLUMN topics text[] NOT NULL DEFAULT '{}';

-- Older installations did not record project creation. Use the first local activity,
-- or migration time when the project has no recorded events.
WITH events AS (
    SELECT project_id,created_at AS first_seen,updated_at AS last_seen FROM issues
    UNION ALL SELECT project_id,created_at,created_at FROM reviews
    UNION ALL SELECT project_id,created_at,created_at FROM push_events
), history AS (
    SELECT project_id,min(first_seen) AS first_seen,max(last_seen) AS last_seen FROM events GROUP BY project_id
)
UPDATE projects p SET created_at=h.first_seen,last_activity_at=h.last_seen FROM history h WHERE p.id=h.project_id;
UPDATE projects SET created_at=now(),last_activity_at=now() WHERE created_at IS NULL;
ALTER TABLE projects ALTER COLUMN created_at SET NOT NULL, ALTER COLUMN created_at SET DEFAULT now(),
    ALTER COLUMN last_activity_at SET NOT NULL, ALTER COLUMN last_activity_at SET DEFAULT now();

CREATE FUNCTION forge_record_project_activity() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE projects SET last_activity_at=greatest(last_activity_at,statement_timestamp()) WHERE id=NEW.project_id;
    RETURN NULL;
END $$;
CREATE TRIGGER project_issue_activity AFTER INSERT OR UPDATE ON issues
    FOR EACH ROW EXECUTE FUNCTION forge_record_project_activity();
CREATE TRIGGER project_review_activity AFTER INSERT OR UPDATE ON reviews
    FOR EACH ROW EXECUTE FUNCTION forge_record_project_activity();
CREATE TRIGGER project_push_activity AFTER INSERT ON push_events
    FOR EACH ROW EXECUTE FUNCTION forge_record_project_activity();

CREATE TABLE project_stars (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    PRIMARY KEY(project_id,username)
);
CREATE INDEX project_stars_by_user ON project_stars(username,project_id);
