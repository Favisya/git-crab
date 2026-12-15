ALTER TABLE accounts ADD COLUMN password_hash text;
CREATE TABLE browser_sessions (
    digest bytea PRIMARY KEY CHECK (octet_length(digest)=32),
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX browser_sessions_user ON browser_sessions(username);
CREATE INDEX browser_sessions_expiration ON browser_sessions(expires_at);
