CREATE TABLE ci_job_token_group_allowlist (
    destination_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    PRIMARY KEY (destination_id, group_id)
);

CREATE INDEX ci_job_token_allowlist_group ON ci_job_token_group_allowlist(group_id);
