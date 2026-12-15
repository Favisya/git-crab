CREATE INDEX ci_pipeline_schedules_active_owner ON ci_pipeline_schedules(owner,id) WHERE active;

CREATE TABLE ci_schedule_owner_checks (
    owner text PRIMARY KEY REFERENCES accounts(username) ON DELETE CASCADE,
    queued_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_schedule_owner_checks_pending ON ci_schedule_owner_checks(queued_at,owner);

CREATE FUNCTION forge_queue_ci_schedule_owner_check() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- The membership write holds the account lock. Only enqueue work here.
    INSERT INTO ci_schedule_owner_checks(owner)
    SELECT username FROM accounts WHERE username=OLD.username
        AND EXISTS (SELECT FROM ci_pipeline_schedules WHERE owner=OLD.username AND active)
    ON CONFLICT DO NOTHING;
    RETURN NULL;
END $$;

CREATE TRIGGER queue_ci_schedule_owner_after_project_membership
    AFTER DELETE OR UPDATE OF role,expires_at ON members
    FOR EACH ROW EXECUTE FUNCTION forge_queue_ci_schedule_owner_check();
CREATE TRIGGER queue_ci_schedule_owner_after_group_membership
    AFTER DELETE OR UPDATE OF access_level,expires_at ON group_members
    FOR EACH ROW EXECUTE FUNCTION forge_queue_ci_schedule_owner_check();

INSERT INTO ci_schedule_owner_checks(owner)
SELECT DISTINCT s.owner FROM ci_pipeline_schedules s WHERE s.active
    AND NOT EXISTS (SELECT FROM project_access a WHERE a.actor=s.owner AND a.id=s.project_id
                    AND a.role IN ('owner','maintainer','writer'));
