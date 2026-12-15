CREATE TABLE account_registrations (
    username text PRIMARY KEY,
    email text NOT NULL,
    first_name text NOT NULL,
    last_name text NOT NULL,
    password_hash text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE UNIQUE INDEX registrations_email_unique ON account_registrations (lower(email));
ALTER TABLE accounts ADD COLUMN display_name text;
