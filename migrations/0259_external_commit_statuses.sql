ALTER TABLE ci_pipelines DROP CONSTRAINT ci_pipelines_source_check,
    ADD CONSTRAINT ci_pipelines_source_check CHECK (source IN
        ('push','api','web','schedule','parent_pipeline','trigger','pipeline','merge_request_event','external'));

-- CE assigns builds and generic statuses IDs from one sequence. External statuses
-- participate in pipeline results but must never become runnable by a Runner.
CREATE TABLE ci_external_statuses (
    id bigint PRIMARY KEY DEFAULT nextval('ci_jobs_id_seq'),
    pipeline_id bigint NOT NULL REFERENCES ci_pipelines(id) ON DELETE CASCADE,
    name text NOT NULL,
    actor text NOT NULL REFERENCES accounts(username),
    status text NOT NULL CHECK (status IN ('pending','running','success','failed','canceled','skipped')),
    target_url varchar(255),
    description varchar(255),
    coverage double precision,
    retried boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    started_at timestamptz,
    finished_at timestamptz
);
CREATE INDEX ci_external_statuses_pipeline ON ci_external_statuses(pipeline_id, id);
CREATE UNIQUE INDEX ci_external_statuses_current ON ci_external_statuses(pipeline_id, name) WHERE NOT retried;
CREATE INDEX ci_pipeline_commit ON ci_pipelines(project_id, sha, id DESC);

CREATE VIEW ci_commit_statuses AS
SELECT id,pipeline_id,name,retry_actor AS actor,status,stage,stage_index,allow_failure,retried,
       created_at,started_at,finished_at,scheduled_at,bridge_strategy,downstream_pipeline_id,bridge_includes,
       NULL::text AS target_url,NULL::text AS description,NULL::double precision AS coverage
FROM ci_jobs
UNION ALL
SELECT id,pipeline_id,name,actor,status,'external',1000000,false,retried,
       created_at,started_at,finished_at,NULL,NULL,NULL,NULL,target_url,description,coverage
FROM ci_external_statuses;
