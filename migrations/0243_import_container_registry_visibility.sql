ALTER TABLE gitlab_project_policy_imports
    ADD COLUMN container_registry_access_level text
    CHECK (container_registry_access_level IN ('disabled', 'private', 'enabled'));
