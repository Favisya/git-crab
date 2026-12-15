ALTER TABLE generic_packages
    ADD COLUMN composer_metadata jsonb,
    DROP CONSTRAINT generic_packages_package_type_check,
    ADD CHECK (package_type IN ('generic', 'npm', 'maven', 'nuget', 'pypi', 'helm',
                                'terraform_module', 'composer', 'conan'));

-- A version can contain several wheels, chart channels or recipe revisions.
-- Keep the protocol metadata with the exact bytes that it describes.
ALTER TABLE generic_package_files ADD COLUMN metadata jsonb;
