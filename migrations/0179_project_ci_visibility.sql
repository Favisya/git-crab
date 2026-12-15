ALTER TABLE projects
    ADD COLUMN public_jobs boolean,
    ADD COLUMN builds_access_level text,
    ADD CONSTRAINT project_ci_visibility_pair CHECK (
        (public_jobs IS NULL AND builds_access_level IS NULL)
        OR (public_jobs IS NOT NULL AND builds_access_level IS NOT NULL
            AND builds_access_level IN ('disabled','private','enabled'))
    );
