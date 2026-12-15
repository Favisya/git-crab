ALTER TABLE integration_deliveries DROP CONSTRAINT integration_deliveries_event_type_check,
    ADD CONSTRAINT integration_deliveries_event_type_check CHECK (
        event_type IN ('push','tag_push','pipeline','issue','confidential_issue',
                       'merge_request','note','confidential_note')
    );

-- Issue and merge request hooks use singular event names, but their API
-- settings are plural. An ordinary subscription never authorizes private data.
CREATE FUNCTION integration_uses_webhook_payload(slug text, event text)
RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE
        WHEN slug IN ('jenkins','drone-ci','packagist','buildkite')
            THEN event IN ('push','tag_push','merge_request')
        WHEN slug='squash-tm' THEN event IN ('issue','confidential_issue')
        ELSE false
    END
$$;

CREATE FUNCTION integration_probes_tracker(slug text, event text)
RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT event='push' AND slug IN (
        'bugzilla','clickup','custom-issue-tracker','ewm','linear','phorge','redmine','youtrack'
    )
$$;

CREATE OR REPLACE FUNCTION project_event_integrations(target uuid, event text)
RETURNS SETOF integrations LANGUAGE sql STABLE AS $$
    SELECT * FROM integration_sources(target,NULL)
    WHERE active AND (
        slug IN ('slack','mattermost','discord','microsoft-teams',
                 'pumble','hangouts-chat','webex-teams','unify-circuit')
        OR integration_uses_webhook_payload(slug,event)
        OR integration_probes_tracker(slug,event)
    )
      AND events -> (CASE event
          WHEN 'issue' THEN 'issues_events'
          WHEN 'confidential_issue' THEN 'confidential_issues_events'
          WHEN 'merge_request' THEN 'merge_requests_events'
          ELSE event || '_events' END) = 'true'::jsonb
$$;

-- A single event can have both destinations. Only service integrations
-- receive the original hook document. Chat rows only store the fields
-- used to render a message, and some updates have no chat message.
CREATE FUNCTION enqueue_integration_event(target uuid, kind text, snapshot jsonb, hook jsonb)
RETURNS void LANGUAGE sql AS $$
    WITH destinations AS MATERIALIZED (
        SELECT i.id, integration_uses_webhook_payload(i.slug,kind) AS use_hook,
               integration_probes_tracker(i.slug,kind) AS probe
        FROM project_event_integrations(target,kind) selected
        JOIN integrations i ON i.id=selected.id AND i.updated_at=selected.updated_at
        ORDER BY i.id FOR SHARE OF i
    )
    INSERT INTO integration_deliveries(integration_id,project_id,event_type,payload)
    SELECT id,target,kind,CASE WHEN probe THEN '{}'::jsonb WHEN use_hook THEN hook ELSE snapshot END
    FROM destinations WHERE probe OR use_hook OR snapshot IS NOT NULL
$$;

-- Do not replay an old public snapshot after the issue becomes confidential.
CREATE FUNCTION revoke_public_issue_deliveries() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM integration_deliveries
    WHERE project_id=NEW.project_id AND event_type IN ('issue','note')
        AND ((payload->>'target'='issue' AND payload->>'iid'=NEW.iid::text)
          OR (event_type='issue' AND payload#>>'{object_attributes,iid}'=NEW.iid::text));
    RETURN NEW;
END;
$$;
CREATE TRIGGER revoke_public_issue_deliveries
    AFTER UPDATE OF confidential ON issues
    FOR EACH ROW WHEN (NEW.confidential AND NOT OLD.confidential)
    EXECUTE FUNCTION revoke_public_issue_deliveries();
