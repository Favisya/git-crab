CREATE TABLE namespace_package_settings (
    namespace_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    project_id uuid REFERENCES projects(id) ON DELETE CASCADE,
    generic_duplicates_allowed boolean NOT NULL DEFAULT true,
    generic_duplicate_exception_regex text NOT NULL DEFAULT '',
    npm_package_requests_forwarding boolean,
    lock_npm_package_requests_forwarding boolean NOT NULL DEFAULT false,
    npm_allow_packages_in_multiple_projects boolean,
    UNIQUE NULLS NOT DISTINCT (namespace_id,project_id),
    CHECK (num_nonnulls(namespace_id,project_id)=1),
    CHECK (NOT lock_npm_package_requests_forwarding OR npm_package_requests_forwarding IS NOT NULL)
);
CREATE INDEX namespace_package_settings_project ON namespace_package_settings(project_id)
    WHERE project_id IS NOT NULL;
