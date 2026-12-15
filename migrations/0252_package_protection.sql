CREATE TABLE package_protection_rules (
    id bigint PRIMARY KEY GENERATED ALWAYS AS IDENTITY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    package_type text NOT NULL CHECK (package_type IN (
        'cargo','conan','generic','helm','maven','npm','nuget','pypi','rubygems','terraform_module'
    )),
    package_name_pattern text NOT NULL CHECK (char_length(package_name_pattern) BETWEEN 1 AND 255),
    minimum_access_level_for_push smallint CHECK (minimum_access_level_for_push IN (40,50,60)),
    minimum_access_level_for_delete smallint CHECK (minimum_access_level_for_delete IN (50,60)),
    CHECK (minimum_access_level_for_push IS NOT NULL OR minimum_access_level_for_delete IS NOT NULL),
    UNIQUE(project_id,package_type,package_name_pattern)
);
