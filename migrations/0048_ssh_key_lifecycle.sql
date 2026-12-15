ALTER TABLE ssh_keys
    ADD COLUMN api_id bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    ADD COLUMN public_key text,
    ADD COLUMN created_at timestamptz,
    ADD COLUMN last_used_at timestamptz,
    ADD COLUMN expires_at timestamptz,
    ADD COLUMN usage_type text NOT NULL DEFAULT 'auth_and_signing'
        CHECK(usage_type IN ('auth','signing','auth_and_signing'));
-- Old records contained only a fingerprint. Keep their unknown creation time.
ALTER TABLE ssh_keys ALTER COLUMN created_at SET DEFAULT now();
CREATE VIEW authenticating_ssh_keys AS SELECT * FROM ssh_keys
    WHERE usage_type IN ('auth','auth_and_signing')
    AND (expires_at IS NULL OR expires_at > clock_timestamp());
