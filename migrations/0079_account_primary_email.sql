ALTER TABLE accounts ADD COLUMN primary_email text;
CREATE UNIQUE INDEX accounts_primary_email_unique ON accounts (lower(primary_email))
WHERE primary_email IS NOT NULL;
