ALTER TABLE generic_packages
    DROP CONSTRAINT generic_packages_status_check,
    DROP CONSTRAINT generic_packages_project_id_package_type_name_version_key,
    ADD COLUMN pending_delete_at timestamptz,
    ADD CHECK (status IN ('default', 'hidden', 'processing', 'error', 'pending_destruction', 'deprecated')),
    ADD CHECK ((status = 'pending_destruction') = (pending_delete_at IS NOT NULL));

CREATE UNIQUE INDEX generic_packages_installable_identity
    ON generic_packages(project_id, package_type, name, version)
    WHERE status <> 'pending_destruction';

ALTER TABLE generic_package_files ADD COLUMN pending_delete_at timestamptz;

CREATE INDEX generic_package_pending_cleanup ON generic_packages(pending_delete_at, id)
    WHERE pending_delete_at IS NOT NULL;
CREATE INDEX generic_package_file_pending_cleanup ON generic_package_files(pending_delete_at, id)
    WHERE pending_delete_at IS NOT NULL;

CREATE FUNCTION forge_package_cleanup_at() RETURNS timestamptz LANGUAGE sql STABLE AS $$
    SELECT date_trunc('hour', statement_timestamp() - interval '20 minutes') + interval '80 minutes';
$$;
