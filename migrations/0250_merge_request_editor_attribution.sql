ALTER TABLE reviews
    ADD COLUMN updated_by_id bigint REFERENCES accounts(api_id) ON DELETE SET NULL,
    ADD COLUMN last_edited_by_id bigint REFERENCES accounts(api_id) ON DELETE SET NULL,
    ADD COLUMN last_edited_at timestamptz;
