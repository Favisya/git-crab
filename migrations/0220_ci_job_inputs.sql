ALTER TABLE ci_jobs
    ADD COLUMN job_input_spec jsonb NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN job_input_values bytea;
