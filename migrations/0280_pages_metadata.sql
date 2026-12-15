ALTER TABLE pages_deployments
    ADD COLUMN archive_size integer NOT NULL DEFAULT 0,
    ADD COLUMN file_count integer NOT NULL DEFAULT 0,
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();
