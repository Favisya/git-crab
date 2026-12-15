-- Older projects have never accepted pipeline variable overrides.
ALTER TABLE projects ADD COLUMN pipeline_variable_role text NOT NULL DEFAULT 'no_one_allowed'
    CHECK (pipeline_variable_role IN ('no_one_allowed', 'developer', 'maintainer', 'owner'));
ALTER TABLE projects ALTER COLUMN pipeline_variable_role SET DEFAULT 'developer';

CREATE TABLE ci_pipeline_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    pipeline_id bigint NOT NULL REFERENCES ci_pipelines(id) ON DELETE CASCADE,
    key text NOT NULL,
    encrypted_value bytea,
    variable_type text NOT NULL CHECK (variable_type IN ('env_var', 'file')),
    raw boolean NOT NULL,
    UNIQUE (pipeline_id, key)
);
