ALTER TABLE gitlab_project_policy_imports ADD COLUMN container_expiration_policy jsonb
    CHECK (container_expiration_policy IS NULL OR (
        jsonb_typeof(container_expiration_policy) = 'object'
        AND container_expiration_policy->'enabled' = 'false'::jsonb
        AND container_expiration_policy ?& ARRAY[
            'cadence', 'enabled', 'keep_n', 'older_than', 'name_regex', 'name_regex_keep', 'next_run_at'
        ]
        AND container_expiration_policy - ARRAY[
            'cadence', 'enabled', 'keep_n', 'older_than', 'name_regex', 'name_regex_keep', 'next_run_at'
        ] = '{}'::jsonb
    ));
