ALTER TABLE generic_packages
    ADD COLUMN package_type text NOT NULL DEFAULT 'generic' CHECK (package_type IN ('generic','npm')),
    ADD COLUMN npm_manifest jsonb,
    DROP CONSTRAINT generic_packages_project_id_name_version_key,
    ADD UNIQUE(project_id,package_type,name,version),
    ADD CHECK ((package_type='npm')=(npm_manifest IS NOT NULL));

ALTER TABLE generic_package_files ADD COLUMN sha1 text CHECK (sha1 IS NULL OR sha1 ~ '^[0-9a-f]{40}$');

CREATE TABLE npm_package_tags (
    id bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    package_name text NOT NULL,
    tag text NOT NULL,
    package_id bigint NOT NULL REFERENCES generic_packages(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(project_id,package_name,tag)
);
CREATE INDEX npm_package_tags_version ON npm_package_tags(package_id);
