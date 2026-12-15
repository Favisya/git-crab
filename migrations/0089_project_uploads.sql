CREATE TABLE project_uploads (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    secret text NOT NULL CHECK (secret ~ '^[0-9a-f]{32}$'),
    filename text NOT NULL,
    uploaded_by text REFERENCES accounts(username) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    size bigint NOT NULL DEFAULT 0 CHECK (size BETWEEN 0 AND 104857600),
    sha256 bytea CHECK (octet_length(sha256) = 32),
    file_header bytea NOT NULL DEFAULT ''::bytea,
    UNIQUE (project_id, secret, filename)
);
CREATE INDEX project_uploads_created ON project_uploads(project_id, created_at DESC, id DESC);
CREATE TABLE project_upload_chunks (
    upload_id bigint NOT NULL REFERENCES project_uploads(id) ON DELETE CASCADE,
    chunk_no integer NOT NULL CHECK (chunk_no >= 0),
    contents bytea NOT NULL CHECK (octet_length(contents) BETWEEN 1 AND 262144),
    PRIMARY KEY(upload_id, chunk_no)
);
CREATE TABLE gitlab_upload_imports (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    secret text NOT NULL,
    filename text NOT NULL,
    sha256 bytea NOT NULL CHECK (octet_length(sha256) = 32),
    upload_id bigint REFERENCES project_uploads(id) ON DELETE SET NULL,
    PRIMARY KEY(project_id, secret, filename)
);
