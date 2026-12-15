CREATE TABLE ci_pipeline_schedules (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    owner text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    description text NOT NULL,
    reference text NOT NULL,
    cron text NOT NULL,
    cron_timezone text NOT NULL DEFAULT 'UTC',
    active boolean NOT NULL DEFAULT true,
    next_run_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ci_pipeline_schedules_project ON ci_pipeline_schedules(project_id,id);
CREATE INDEX ci_pipeline_schedules_due ON ci_pipeline_schedules(next_run_at,id) WHERE active;
CREATE TABLE ci_pipeline_schedule_plays (
    schedule_id bigint NOT NULL REFERENCES ci_pipeline_schedules(id) ON DELETE CASCADE,
    actor text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    played_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(schedule_id,actor)
);
ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_source_check,
    DROP CONSTRAINT ci_pipelines_push_source_check,
    ADD CONSTRAINT ci_pipelines_source_check CHECK (source IN ('push','api','web','schedule')),
    ADD CONSTRAINT ci_pipelines_push_source_check
        CHECK ((source='push' AND push_receipt IS NOT NULL AND checkout_id=push_receipt)
            OR (source<>'push' AND push_receipt IS NULL)),
    ADD COLUMN schedule_id bigint REFERENCES ci_pipeline_schedules(id) ON DELETE SET NULL,
    ADD CHECK (schedule_id IS NULL OR source='schedule');
CREATE INDEX ci_pipelines_schedule ON ci_pipelines(schedule_id,id) WHERE schedule_id IS NOT NULL;
