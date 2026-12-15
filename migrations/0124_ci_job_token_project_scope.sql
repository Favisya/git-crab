CREATE TABLE ci_job_token_project_allowlist (
    destination_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    job_project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    PRIMARY KEY (destination_id, job_project_id)
);

CREATE INDEX ci_job_token_allowlist_job_project ON ci_job_token_project_allowlist(job_project_id);
