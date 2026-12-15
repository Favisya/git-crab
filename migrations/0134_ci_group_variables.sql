CREATE TABLE ci_group_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    group_id bigint NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    key text NOT NULL,
    encrypted_value bytea NOT NULL,
    variable_type text NOT NULL CHECK (variable_type IN ('env_var','file')),
    protected boolean NOT NULL,
    raw boolean NOT NULL,
    masked boolean NOT NULL,
    hidden boolean NOT NULL CHECK (NOT hidden OR masked),
    description text,
    environment_scope text NOT NULL,
    UNIQUE (group_id,key,environment_scope)
);
