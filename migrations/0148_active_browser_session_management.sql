ALTER TABLE browser_sessions
    ADD COLUMN public_id uuid NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    ADD COLUMN created_at timestamptz;

ALTER TABLE browser_sessions ALTER COLUMN created_at SET DEFAULT CURRENT_TIMESTAMP;
