CREATE TABLE generic_packages (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name text NOT NULL,
    version text NOT NULL,
    status text NOT NULL CHECK(status IN ('default','hidden')),
    latest_pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    creator text NOT NULL REFERENCES accounts(username),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    last_downloaded_at timestamptz,
    UNIQUE(project_id,name,version)
);
CREATE TABLE generic_package_files (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    package_id bigint NOT NULL REFERENCES generic_packages(id) ON DELETE CASCADE,
    path text NOT NULL,
    pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    data bytea NOT NULL CHECK(octet_length(data)<=16777216),
    sha256 text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX generic_package_file_latest ON generic_package_files(package_id,path,id DESC);
