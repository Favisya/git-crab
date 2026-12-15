ALTER TABLE ssh_keys
    ADD COLUMN deploy boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT deploy OR (usage_type = 'auth' AND public_key IS NOT NULL));

CREATE OR REPLACE VIEW authenticating_ssh_keys AS SELECT * FROM ssh_keys
    WHERE NOT deploy AND usage_type IN ('auth','auth_and_signing')
    AND (expires_at IS NULL OR expires_at > clock_timestamp());

CREATE TABLE project_deploy_keys (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    key_id uuid NOT NULL REFERENCES ssh_keys(id) ON DELETE CASCADE,
    can_push boolean NOT NULL DEFAULT false,
    PRIMARY KEY (project_id, key_id)
);
CREATE INDEX project_deploy_keys_key ON project_deploy_keys(key_id);
