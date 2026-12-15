ALTER TABLE ci_jobs ADD COLUMN yaml_variables jsonb NOT NULL DEFAULT '{}'::jsonb;
ALTER TABLE ci_pipelines ADD COLUMN protected_ref boolean NOT NULL DEFAULT false;
CREATE TABLE ci_project_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    key text NOT NULL,
    encrypted_value bytea NOT NULL,
    variable_type text NOT NULL CHECK(variable_type IN ('env_var','file')),
    protected boolean NOT NULL,
    raw boolean NOT NULL,
    masked boolean NOT NULL,
    hidden boolean NOT NULL CHECK(NOT hidden OR masked),
    description text,
    environment_scope text NOT NULL,
    UNIQUE(project_id,key,environment_scope)
);
CREATE TABLE ci_variable_key_state (
    singleton boolean PRIMARY KEY CHECK(singleton),
    fingerprint bytea NOT NULL
);
