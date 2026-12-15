CREATE TABLE ci_pipeline_schedule_variables (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    schedule_id bigint NOT NULL REFERENCES ci_pipeline_schedules(id) ON DELETE CASCADE,
    key text NOT NULL CHECK (key ~ '^[A-Za-z0-9_]{1,255}$'),
    encrypted_value bytea NOT NULL,
    variable_type text NOT NULL CHECK (variable_type IN ('env_var','file')),
    UNIQUE(schedule_id,key)
);
