ALTER TABLE ci_jobs ADD COLUMN artifact_paths text[] NOT NULL DEFAULT '{}',
    ADD COLUMN dependencies text[];
CREATE TABLE ci_job_artifacts (
    job_id bigint PRIMARY KEY REFERENCES ci_jobs(id) ON DELETE CASCADE,
    filename text NOT NULL,
    data bytea NOT NULL CHECK(octet_length(data) <= 16777216),
    digest bytea NOT NULL CHECK(octet_length(digest)=32),
    created_at timestamptz NOT NULL DEFAULT now()
);
