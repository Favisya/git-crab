ALTER TABLE ci_pipelines DROP CONSTRAINT ci_pipelines_source_check,
    ADD CONSTRAINT ci_pipelines_source_check CHECK (source IN
        ('push','api','web','schedule','parent_pipeline','trigger','pipeline','merge_request_event','external','chat'));

-- Existing Mattermost approvals were only for displaying help. Never expand
-- a prior consent to include issues, deployments or pipeline creation.
ALTER TABLE mattermost_command_accounts ADD COLUMN can_execute boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT can_execute OR username IS NOT NULL);
