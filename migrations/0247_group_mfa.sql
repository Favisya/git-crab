ALTER TABLE namespaces
    ADD COLUMN require_two_factor_authentication boolean NOT NULL DEFAULT false,
    ADD COLUMN two_factor_grace_period integer NOT NULL DEFAULT 48 CHECK (two_factor_grace_period >= 0),
    ADD COLUMN allow_mfa_for_subgroups boolean NOT NULL DEFAULT true;

CREATE INDEX namespaces_requiring_mfa ON namespaces (id) WHERE require_two_factor_authentication;

ALTER TABLE accounts ADD COLUMN group_mfa_grace_started_at timestamptz;
ALTER TABLE browser_sessions ADD COLUMN group_mfa_grace_skipped_until timestamptz;
