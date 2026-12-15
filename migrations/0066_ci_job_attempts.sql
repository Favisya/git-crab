ALTER TABLE ci_jobs ADD COLUMN retried boolean NOT NULL DEFAULT false,
    ADD COLUMN retry_actor text REFERENCES accounts(username),
    DROP CONSTRAINT ci_jobs_pipeline_id_name_key;
CREATE UNIQUE INDEX ci_jobs_current_attempt ON ci_jobs(pipeline_id, name) WHERE NOT retried;
