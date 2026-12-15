CREATE TABLE browser_remember_tokens (
    digest BYTEA PRIMARY KEY,
    username TEXT NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX browser_remember_tokens_owner ON browser_remember_tokens(username);
