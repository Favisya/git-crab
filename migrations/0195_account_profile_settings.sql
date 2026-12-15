CREATE TABLE account_avatars (
    username TEXT PRIMARY KEY REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    content_type TEXT NOT NULL,
    content BYTEA NOT NULL CHECK (octet_length(content) BETWEEN 1 AND 204800)
);

CREATE SEQUENCE account_email_ids;
ALTER TABLE accounts
    ADD COLUMN primary_email_id BIGINT NOT NULL DEFAULT nextval('account_email_ids'),
    ADD COLUMN primary_email_verified_at TIMESTAMPTZ,
    ADD COLUMN secondary_email_window TIMESTAMPTZ,
    ADD COLUMN secondary_email_requests INTEGER NOT NULL DEFAULT 0;
UPDATE accounts SET primary_email_verified_at = statement_timestamp() WHERE primary_email IS NOT NULL;

CREATE TABLE account_secondary_emails (
    id BIGINT PRIMARY KEY DEFAULT nextval('account_email_ids'),
    username TEXT NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    email TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    confirmed_at TIMESTAMPTZ,
    confirmation_sent_at TIMESTAMPTZ,
    confirmation_digest BYTEA UNIQUE
);
CREATE UNIQUE INDEX account_secondary_email_address ON account_secondary_emails (lower(email));
CREATE INDEX account_secondary_email_owner ON account_secondary_emails (username, id);

CREATE FUNCTION forge_check_profile_emails() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    address TEXT;
BEGIN
    IF TG_TABLE_NAME = 'accounts' THEN
        IF TG_OP = 'UPDATE' AND NEW.primary_email IS NOT DISTINCT FROM OLD.primary_email THEN
            RETURN NEW;
        END IF;
        address := lower(NEW.primary_email);
        NEW.primary_email_verified_at := CASE WHEN address IS NOT NULL THEN clock_timestamp() END;
        IF address IS NULL THEN
            RETURN NEW;
        END IF;
    ELSE
        address := lower(NEW.email);
    END IF;
    PERFORM pg_advisory_xact_lock(41032, hashtext(address));
    DELETE FROM account_secondary_emails
        WHERE lower(email) = address AND confirmed_at IS NULL
          AND created_at <= clock_timestamp() - interval '3 days';
    IF TG_TABLE_NAME = 'accounts' THEN
        IF EXISTS(SELECT FROM account_secondary_emails WHERE lower(email) = address) THEN
            RAISE unique_violation USING MESSAGE = 'Email address has already been taken';
        END IF;
    ELSIF EXISTS(SELECT FROM accounts WHERE lower(primary_email) = address)
       OR EXISTS(SELECT FROM account_registrations WHERE lower(email) = address) THEN
        RAISE unique_violation USING MESSAGE = 'Email address has already been taken';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER account_primary_email_namespace
    BEFORE INSERT OR UPDATE OF primary_email ON accounts
    FOR EACH ROW EXECUTE FUNCTION forge_check_profile_emails();

CREATE TRIGGER account_secondary_email_namespace
    BEFORE INSERT ON account_secondary_emails
    FOR EACH ROW EXECUTE FUNCTION forge_check_profile_emails();

ALTER TABLE personal_access_tokens ADD COLUMN last_used_ips TEXT[] NOT NULL DEFAULT '{}';

ALTER TABLE browser_sessions
    ADD COLUMN ip_address TEXT,
    ADD COLUMN user_agent TEXT,
    ADD COLUMN last_seen_at TIMESTAMPTZ;
