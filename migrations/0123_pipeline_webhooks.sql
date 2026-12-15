CREATE TABLE project_webhooks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    url text NOT NULL,
    name varchar(255),
    description varchar(2048),
    pipeline_events boolean NOT NULL,
    enable_ssl_verification boolean NOT NULL,
    encrypted_token bytea,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX project_webhook_project ON project_webhooks(project_id,id);

CREATE TABLE pipeline_webhook_deliveries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    hook_id bigint NOT NULL REFERENCES project_webhooks(id) ON DELETE CASCADE,
    event_id uuid NOT NULL,
    payload jsonb NOT NULL,
    attempts smallint NOT NULL DEFAULT 0,
    available_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(hook_id,event_id)
);
CREATE INDEX pipeline_webhook_ready ON pipeline_webhook_deliveries(available_at,id);
CREATE INDEX pipeline_webhook_hook ON pipeline_webhook_deliveries(hook_id,id);

CREATE FUNCTION enqueue_pipeline_webhook() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    snapshot jsonb;
    event uuid;
BEGIN
    IF (TG_OP = 'UPDATE' AND NEW.status IS NOT DISTINCT FROM OLD.status)
       OR NOT EXISTS (SELECT FROM project_webhooks WHERE project_id=NEW.project_id AND pipeline_events)
    THEN
        RETURN NEW;
    END IF;
    event := gen_random_uuid();
    SELECT jsonb_build_object(
        'object_kind', 'pipeline',
        'object_attributes', jsonb_build_object(
            'id', NEW.id, 'iid', NEW.iid, 'ref', NEW.branch,
            'ref_status_name', CASE WHEN NEW.tag THEN 'tag' ELSE 'branch' END,
            'tag', NEW.tag, 'sha', NEW.sha, 'before_sha', NEW.before_sha,
            'source', NEW.source, 'status', NEW.status, 'protected_ref', NEW.protected_ref,
            'default_branch', NEW.branch=p.default_branch AND NOT NEW.tag,
            'created_at', NEW.created_at,
            'finished_at', CASE WHEN NEW.status IN ('success','failed','skipped','canceled') THEN NEW.updated_at END,
            'root_pipeline_id', CASE WHEN NEW.source <> 'parent_pipeline' THEN NEW.id END
        ),
        'project', jsonb_build_object('id', p.api_id, 'name', coalesce(p.display_name,p.name),
            'path_with_namespace', p.owner || '/' || p.name, 'default_branch', p.default_branch),
        'user', jsonb_build_object('id', a.api_id, 'username', a.username, 'name', a.username),
        'commit', jsonb_build_object('id', NEW.sha),
        'merge_request', NULL,
        'builds', coalesce((
            SELECT jsonb_agg(jsonb_build_object(
                'id', j.id, 'name', j.name, 'stage', j.stage, 'status', j.status,
                'created_at', j.created_at, 'started_at', j.started_at, 'finished_at', j.finished_at,
                'allow_failure', j.allow_failure, 'manual', j.manual_job
            ) ORDER BY j.id)
            FROM ci_jobs j WHERE j.pipeline_id=NEW.id AND NOT j.retried AND j.bridge_includes IS NULL
        ), '[]'::jsonb)
    ) INTO snapshot
    FROM projects p JOIN accounts a ON a.username=NEW.actor WHERE p.id=NEW.project_id;
    -- Serialize the snapshot with updates that change the destination or
    -- disable the hook. Those updates clear the old queue while holding the
    -- same hook row lock.
    WITH destinations AS MATERIALIZED (
        SELECT id FROM project_webhooks WHERE project_id=NEW.project_id AND pipeline_events
        ORDER BY id FOR SHARE
    )
    INSERT INTO pipeline_webhook_deliveries(hook_id,event_id,payload)
        SELECT id,event,snapshot FROM destinations;
    RETURN NEW;
END;
$$;

CREATE TRIGGER pipeline_webhook_after_change
    AFTER INSERT OR UPDATE OF status ON ci_pipelines
    FOR EACH ROW EXECUTE FUNCTION enqueue_pipeline_webhook();
