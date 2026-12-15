CREATE TABLE gitlab_ci_variable_imports (
    target_project uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source_instance text NOT NULL,
    source_project bigint NOT NULL CHECK (source_project > 0),
    variable_key text NOT NULL,
    environment_scope text NOT NULL,
    variable_id bigint UNIQUE REFERENCES ci_project_variables(id) ON DELETE SET NULL,
    PRIMARY KEY (target_project, variable_key, environment_scope)
);
