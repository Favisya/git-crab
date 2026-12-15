ALTER TABLE ci_jobs
    ADD COLUMN bridge_forward_yaml boolean NOT NULL DEFAULT true,
    ADD COLUMN bridge_forward_pipeline boolean NOT NULL DEFAULT false;
