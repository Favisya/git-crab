CREATE TABLE ci_instance_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    instance_owner boolean NOT NULL DEFAULT true CHECK (instance_owner),
    key text NOT NULL UNIQUE,
    encrypted_value bytea NOT NULL,
    variable_type text NOT NULL CHECK (variable_type IN ('env_var','file')),
    protected boolean NOT NULL,
    raw boolean NOT NULL,
    masked boolean NOT NULL,
    hidden boolean NOT NULL CHECK (NOT hidden OR masked),
    description text,
    environment_scope text NOT NULL DEFAULT '*' CHECK (environment_scope = '*')
);
