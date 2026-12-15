ALTER TABLE projects ADD COLUMN packages_enabled boolean NOT NULL DEFAULT true,
    ADD COLUMN package_registry_level text NOT NULL DEFAULT 'enabled'
       CHECK(package_registry_level IN ('disabled','private','enabled','public'));

CREATE TABLE gitlab_project_policy_imports (
    target_project uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL,
    package_registry_level text CHECK(package_registry_level IN ('disabled','private','enabled','public')),
    pipeline_variable_role text CHECK(pipeline_variable_role IN ('no_one_allowed','developer','maintainer','owner')),
    packages_enabled boolean
);
