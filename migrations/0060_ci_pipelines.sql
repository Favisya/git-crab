CREATE TABLE ci_pipeline_counters (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    last_iid bigint NOT NULL
);
CREATE TABLE ci_pipelines (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    iid bigint NOT NULL,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    push_receipt uuid NOT NULL UNIQUE REFERENCES push_events(receipt),
    sha text NOT NULL,
    before_sha text,
    branch text NOT NULL,
    actor text NOT NULL REFERENCES accounts(username),
    status text NOT NULL CHECK(status IN ('pending','running','success','failed','canceled')),
    config_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(project_id,iid)
);
CREATE INDEX ci_pipelines_project_time ON ci_pipelines(project_id,id DESC);
CREATE TABLE ci_jobs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    pipeline_id bigint NOT NULL REFERENCES ci_pipelines(id) ON DELETE CASCADE,
    name text NOT NULL,
    stage text NOT NULL,
    stage_index int NOT NULL,
    script text[] NOT NULL,
    after_script text[] NOT NULL,
    tags text[] NOT NULL,
    status text NOT NULL CHECK(status IN ('created','pending','running','success','failed','skipped','canceled')),
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    UNIQUE(pipeline_id,name)
);
CREATE INDEX ci_jobs_pipeline ON ci_jobs(pipeline_id,stage_index,id);
CREATE INDEX ci_jobs_pending ON ci_jobs(id) WHERE status='pending';
