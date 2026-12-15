ALTER TABLE project_webhooks
    ADD COLUMN issues_events boolean NOT NULL DEFAULT false,
    ADD COLUMN confidential_issues_events boolean NOT NULL DEFAULT false;

ALTER TABLE pipeline_webhook_deliveries DROP CONSTRAINT pipeline_webhook_deliveries_event_type_check,
    ADD CHECK (event_type IN ('pipeline', 'job', 'deployment', 'issue', 'confidential_issue'));
