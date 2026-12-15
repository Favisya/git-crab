ALTER TABLE accounts
    ADD COLUMN selected_commit_email TEXT,
    ADD COLUMN notification_email TEXT,
    ADD COLUMN notified_of_own_activity BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN pending_primary_email TEXT,
    ADD COLUMN primary_email_confirmation BYTEA UNIQUE,
    ADD COLUMN primary_email_confirmation_expires_at TIMESTAMPTZ;

CREATE FUNCTION forge_verified_email(actor TEXT, address TEXT) RETURNS BOOLEAN
LANGUAGE SQL STABLE AS $$
    SELECT EXISTS(SELECT FROM accounts WHERE username=actor AND primary_email=address)
        OR EXISTS(SELECT FROM account_secondary_emails WHERE username=actor AND email=address
                  AND confirmed_at IS NOT NULL)
$$;
