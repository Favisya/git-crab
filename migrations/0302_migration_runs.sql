-- One coordinated migration per source instance. The row pins everything a resume depends on.
CREATE TABLE migration_runs (
    source_instance text PRIMARY KEY,
    manifest_sha256 text NOT NULL CHECK (manifest_sha256 ~ '^[0-9a-f]{64}$'),
    build_sha256 text NOT NULL CHECK (build_sha256 ~ '^[0-9a-f]{64}$'),
    storage text NOT NULL,
    started_at timestamptz NOT NULL DEFAULT now()
);

-- A stage without a row is repeated on resume. Importers recognize their own receipts.
CREATE TABLE migration_checkpoints (
    source_instance text NOT NULL REFERENCES migration_runs(source_instance) ON DELETE CASCADE,
    object text NOT NULL,
    stage text NOT NULL,
    input_sha256 text NOT NULL CHECK (input_sha256 ~ '^[0-9a-f]{64}$'),
    -- The pinned Git snapshot of a repository stage.
    result_sha256 text CHECK (result_sha256 ~ '^[0-9a-f]{64}$'),
    completed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (source_instance, object, stage)
);
