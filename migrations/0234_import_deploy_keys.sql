CREATE TABLE gitlab_deploy_key_import_projects (
    source_instance text NOT NULL,
    source_project bigint NOT NULL CHECK (source_project > 0),
    target_project uuid UNIQUE REFERENCES projects(id) ON DELETE SET NULL,
    PRIMARY KEY (source_instance, source_project)
);

CREATE TABLE gitlab_deploy_key_imports (
    source_instance text NOT NULL,
    source_key bigint NOT NULL CHECK (source_key > 0),
    source_user bigint NOT NULL CHECK (source_user > 0),
    fingerprint text NOT NULL UNIQUE,
    owner_username text NOT NULL,
    title text NOT NULL,
    expires_at timestamptz,
    key_id uuid UNIQUE REFERENCES ssh_keys(id) ON DELETE SET NULL,
    PRIMARY KEY (source_instance, source_key)
);

CREATE TABLE gitlab_deploy_key_grant_imports (
    source_instance text NOT NULL,
    source_project bigint NOT NULL,
    source_key bigint NOT NULL,
    can_push boolean NOT NULL,
    PRIMARY KEY (source_instance, source_project, source_key),
    FOREIGN KEY (source_instance, source_project)
        REFERENCES gitlab_deploy_key_import_projects(source_instance, source_project),
    FOREIGN KEY (source_instance, source_key)
        REFERENCES gitlab_deploy_key_imports(source_instance, source_key)
);
