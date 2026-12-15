ALTER TABLE accounts
    ADD COLUMN login_failed_attempts integer NOT NULL DEFAULT 0 CHECK (login_failed_attempts >= 0),
    ADD COLUMN login_locked_until timestamptz,
    ADD COLUMN login_unlock_digest bytea UNIQUE CHECK (octet_length(login_unlock_digest) = 32);
