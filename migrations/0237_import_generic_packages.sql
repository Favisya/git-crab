CREATE TABLE gitlab_generic_package_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_instance text NOT NULL,
    source_project bigint NOT NULL CHECK (source_project > 0),
    source_package bigint NOT NULL CHECK (source_package > 0),
    package_id bigint UNIQUE REFERENCES generic_packages(id) ON DELETE SET NULL,
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    PRIMARY KEY (target_project, source_instance, source_project, source_package)
);

CREATE TABLE gitlab_generic_package_file_imports (
    target_project uuid NOT NULL,
    source_instance text NOT NULL,
    source_project bigint NOT NULL,
    source_package bigint NOT NULL,
    source_file bigint NOT NULL CHECK (source_file > 0),
    file_id bigint UNIQUE REFERENCES generic_package_files(id) ON DELETE SET NULL,
    PRIMARY KEY (target_project, source_instance, source_project, source_file),
    FOREIGN KEY (target_project, source_instance, source_project, source_package)
        REFERENCES gitlab_generic_package_imports ON DELETE CASCADE
);
CREATE INDEX gitlab_generic_package_file_parent
    ON gitlab_generic_package_file_imports(target_project, source_instance, source_project, source_package);
