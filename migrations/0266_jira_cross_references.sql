-- The cursor advances only after a confirmed write to Jira. It contains
-- an issue id, the number of completed transitions and a comment flag.
ALTER TABLE integration_deliveries ADD COLUMN jira_progress jsonb;

CREATE OR REPLACE FUNCTION integration_uses_webhook_payload(slug text, event text)
RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE
        WHEN slug='jira' THEN event IN ('push','merge_request','issue','note')
        WHEN slug='datadog' THEN event IN
            ('push','tag_push','merge_request','note','pipeline','job','archive_trace')
        WHEN slug IN ('jenkins','drone-ci','packagist','buildkite')
            THEN event IN ('push','tag_push','merge_request')
        WHEN slug='teamcity' THEN event IN ('push','merge_request')
        WHEN slug IN ('asana','assembla','pivotaltracker','bamboo','irker') THEN event='push'
        WHEN slug='squash-tm' THEN event IN ('issue','confidential_issue')
        ELSE false
    END
$$;

CREATE OR REPLACE FUNCTION project_event_integrations(target uuid, event text)
RETURNS SETOF integrations LANGUAGE sql STABLE AS $$
    SELECT * FROM integration_sources(target,NULL)
    WHERE active AND (
        slug IN ('slack','mattermost','discord','microsoft-teams',
                 'pumble','hangouts-chat','webex-teams','unify-circuit','matrix','telegram')
        OR (slug IN ('pushover','campfire') AND event='push')
        OR (slug='emails-on-push' AND event IN ('push','tag_push'))
        OR (slug='pipelines-email' AND event='pipeline')
        OR integration_uses_webhook_payload(slug,event)
        OR integration_probes_tracker(slug,event)
    )
      -- Jira cross-references have their own flags. Closing an external issue
      -- is independent of whether mentioning it should create a comment.
      AND (slug='jira' OR events -> (CASE event
          WHEN 'issue' THEN 'issues_events'
          WHEN 'confidential_issue' THEN 'confidential_issues_events'
          WHEN 'merge_request' THEN 'merge_requests_events'
          ELSE event || '_events' END) = 'true'::jsonb)
$$;
