CREATE TABLE account_password_resets (
  username text PRIMARY KEY REFERENCES accounts(username) ON DELETE CASCADE,
  token_digest bytea NOT NULL UNIQUE CHECK (octet_length(token_digest) = 32),
  requested_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE FUNCTION forge_revoke_password_reset() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM account_password_resets WHERE username = NEW.username;
  RETURN NEW;
END;
$$;
CREATE TRIGGER revoke_password_reset AFTER UPDATE OF password_hash, primary_email ON accounts
FOR EACH ROW EXECUTE FUNCTION forge_revoke_password_reset();
