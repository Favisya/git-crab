CREATE TABLE gitlab_repository_import_projects (
    source_id bigint PRIMARY KEY CHECK (source_id > 0),
    source_instance text NOT NULL CHECK (source_instance ~ '^[A-Za-z0-9._-]{1,128}$'),
    target_project uuid UNIQUE REFERENCES projects(id) ON DELETE SET NULL
);
