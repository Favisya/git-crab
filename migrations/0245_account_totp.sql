CREATE TABLE account_totp (
    id bigint PRIMARY KEY REFERENCES accounts(api_id) ON DELETE CASCADE,
    secret bytea NOT NULL CHECK (octet_length(secret)=48),
    last_counter bigint CHECK (last_counter>=0),
    recovery_hashes bytea[] NOT NULL DEFAULT '{}'
);

CREATE TABLE account_totp_challenges (
    digest bytea PRIMARY KEY CHECK (octet_length(digest)=32),
    account_id bigint NOT NULL REFERENCES account_totp(id) ON DELETE CASCADE,
    password_fingerprint bytea NOT NULL CHECK (octet_length(password_fingerprint)=32),
    remember boolean NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX account_totp_challenge_user ON account_totp_challenges(account_id);
CREATE INDEX account_totp_challenge_expiry ON account_totp_challenges(expires_at);
