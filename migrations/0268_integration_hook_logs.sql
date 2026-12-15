ALTER TABLE integration_deliveries ADD COLUMN manual_retry boolean NOT NULL DEFAULT false;

-- Keep only the queued event for an explicit resend. Never keep the endpoint,
-- outbound headers, credentials, or the remote server's response body here.
CREATE TABLE integration_hook_logs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    integration_id bigint NOT NULL REFERENCES integrations(id) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    event_type text NOT NULL,
    event_id uuid NOT NULL,
    payload jsonb NOT NULL,
    attempt smallint NOT NULL CHECK (attempt BETWEEN 1 AND 3),
    response_status text NOT NULL,
    execution_duration double precision NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX integration_logs_recent ON integration_hook_logs(project_id,integration_id,id DESC);
CREATE INDEX integration_logs_expiry ON integration_hook_logs(created_at,id);
CREATE INDEX integration_logs_setting ON integration_hook_logs(integration_id);

-- Do not restore an old event after a project temporarily overrides a group
-- integration. In-place credential key re-encryption leaves updated_at alone.
CREATE FUNCTION invalidate_integration_hook_logs() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM integration_hook_logs h USING integrations source
    WHERE source.id=h.integration_id AND source.slug=NEW.slug AND (
        source.id=NEW.id OR h.project_id=NEW.project_id OR
        (NEW.group_id IS NOT NULL AND source.group_id IS NOT NULL AND EXISTS (
            SELECT FROM projects p JOIN namespaces n ON n.id=p.namespace_id
            WHERE p.id=h.project_id AND NEW.group_id=ANY(n.traversal_ids)
        ) AND NOT EXISTS (
            SELECT FROM integration_sources(h.project_id,NULL)
            WHERE id=source.id AND active
        )));
    RETURN NULL;
END;
$$;

CREATE TRIGGER invalidate_integration_hook_logs
AFTER INSERT OR UPDATE OF updated_at ON integrations
FOR EACH ROW WHEN (NEW.slug IN ('jenkins','datadog','packagist','drone-ci','buildkite','squash-tm'))
EXECUTE FUNCTION invalidate_integration_hook_logs();

CREATE FUNCTION invalidate_issue_hook_logs() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='UPDATE' AND NEW.confidential=OLD.confidential THEN
        RETURN NULL;
    END IF;
    DELETE FROM integration_hook_logs WHERE project_id=OLD.project_id AND (
        (event_type IN ('issue','confidential_issue') AND payload#>>'{object_attributes,id}'=OLD.id::text)
        OR (event_type='note' AND payload#>>'{issue,id}'=OLD.id::text));
    RETURN NULL;
END;
$$;
CREATE TRIGGER invalidate_issue_hook_logs
AFTER UPDATE OF confidential OR DELETE ON issues
FOR EACH ROW EXECUTE FUNCTION invalidate_issue_hook_logs();
