ALTER TABLE accounts ADD COLUMN instance_admin boolean NOT NULL DEFAULT false;

CREATE TABLE personal_access_tokens (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    name text NOT NULL CHECK (length(name) BETWEEN 1 AND 255),
    description text NOT NULL DEFAULT '',
    digest bytea NOT NULL UNIQUE CHECK (octet_length(digest) = 32),
    scopes text[] NOT NULL CHECK (cardinality(scopes) > 0 AND scopes <@ ARRAY['api','read_api','read_repository','write_repository']::text[]),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at date NOT NULL,
    last_used_at timestamptz,
    revoked_at timestamptz
);
CREATE INDEX personal_tokens_owner_id ON personal_access_tokens(username,id);
