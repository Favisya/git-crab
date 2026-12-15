CREATE TABLE oauth_applications (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name text NOT NULL,
    client_id text NOT NULL UNIQUE,
    secret_digest bytea NOT NULL UNIQUE,
    redirect_uris text[] NOT NULL CHECK (cardinality(redirect_uris)>0),
    scopes text[] NOT NULL CHECK (cardinality(scopes)>0),
    confidential boolean NOT NULL
);

CREATE TABLE oauth_authorization_codes (
    digest bytea PRIMARY KEY,
    application_id bigint NOT NULL REFERENCES oauth_applications(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    redirect_uri text NOT NULL,
    scopes text[] NOT NULL,
    challenge text,
    expires_at timestamptz NOT NULL DEFAULT (statement_timestamp()+interval '10 minutes')
);
CREATE INDEX oauth_codes_application ON oauth_authorization_codes(application_id);
CREATE INDEX oauth_codes_expiry ON oauth_authorization_codes(expires_at);

CREATE TABLE oauth_grants (
    digest bytea PRIMARY KEY,
    refresh_digest bytea NOT NULL UNIQUE,
    application_id bigint NOT NULL REFERENCES oauth_applications(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE ON DELETE CASCADE,
    scopes text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT statement_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT (statement_timestamp()+interval '2 hours')
);
CREATE INDEX oauth_grants_application ON oauth_grants(application_id,username);
