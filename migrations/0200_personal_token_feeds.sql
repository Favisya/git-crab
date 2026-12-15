CREATE TABLE account_personal_token_feeds (
    username TEXT PRIMARY KEY REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    token TEXT NOT NULL UNIQUE,
    calendar_digest BYTEA NOT NULL UNIQUE
);
