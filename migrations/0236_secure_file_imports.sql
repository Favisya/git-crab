CREATE TABLE ci_secure_files (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    id bigint NOT NULL CHECK (id > 0),
    name text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 255),
    checksum bytea NOT NULL CHECK (octet_length(checksum) = 32),
    ciphertext bytea CHECK (octet_length(ciphertext) BETWEEN 29 AND 5242908),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz,
    metadata jsonb,
    source_instance text,
    source_project bigint CHECK (source_project > 0),
    CHECK ((source_instance IS NULL) = (source_project IS NULL)),
    PRIMARY KEY (project_id, id)
);

CREATE UNIQUE INDEX ci_secure_files_active_name
    ON ci_secure_files(project_id,name) WHERE ciphertext IS NOT NULL;

CREATE INDEX ci_secure_files_active_created
    ON ci_secure_files(project_id,created_at DESC,id DESC) WHERE ciphertext IS NOT NULL;
