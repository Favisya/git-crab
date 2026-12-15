CREATE TABLE ssh_keys (
    id uuid PRIMARY KEY,
    username text NOT NULL REFERENCES accounts(username),
    title text NOT NULL,
    fingerprint text NOT NULL UNIQUE
);
CREATE INDEX ssh_keys_user ON ssh_keys(username);
