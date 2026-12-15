ALTER TABLE personal_access_tokens DROP CONSTRAINT personal_access_tokens_scopes_check;
ALTER TABLE personal_access_tokens ADD CONSTRAINT personal_access_tokens_scopes_check
    CHECK (cardinality(scopes) > 0 AND scopes <@ ARRAY[
        'api','read_api','read_repository','write_repository','read_registry','write_registry','self_rotate'
    ]::text[]);
