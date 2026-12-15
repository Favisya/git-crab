CREATE TABLE project_repository_usage (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    repository_size bigint NOT NULL,
    commit_count bigint NOT NULL,
    lfs_objects_size bigint NOT NULL,
    measured_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE project_repository_tasks (
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('eager','measure')),
    job_id text NOT NULL DEFAULT substr(replace(gen_random_uuid()::text,'-',''),1,24),
    generation bigint NOT NULL DEFAULT 1,
    due_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(project_id,kind)
);
CREATE INDEX repository_tasks_due ON project_repository_tasks(due_at);
CREATE FUNCTION forge_queue_repository_measurement() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO project_repository_tasks (project_id,kind,due_at)
    VALUES(NEW.project_id,'measure',now()+interval '30 seconds')
    ON CONFLICT(project_id,kind) DO UPDATE SET generation=project_repository_tasks.generation+1;
    RETURN NEW;
END;
$$;
CREATE TRIGGER queue_repository_measurement AFTER INSERT ON push_events
FOR EACH ROW EXECUTE FUNCTION forge_queue_repository_measurement();
