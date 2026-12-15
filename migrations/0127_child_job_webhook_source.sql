-- Existing outbox snapshots retain their original payload and idempotency key.
CREATE OR REPLACE FUNCTION enqueue_job_webhook() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    project uuid;
    snapshot jsonb;
    event uuid;
BEGIN
    IF NEW.bridge_includes IS NOT NULL OR
       (TG_OP = 'UPDATE' AND (NEW.status IS NOT DISTINCT FROM OLD.status OR
          NEW.status NOT IN ('pending', 'running', 'success', 'failed', 'canceled')))
    THEN
        RETURN NEW;
    END IF;

    SELECT project_id INTO project FROM ci_pipelines WHERE id=NEW.pipeline_id;
    IF NOT EXISTS (SELECT FROM project_webhooks WHERE project_id=project AND job_events) THEN
        RETURN NEW;
    END IF;

    event := gen_random_uuid();
    SELECT jsonb_build_object(
        'object_kind', 'build', 'ref', c.branch, 'tag', c.tag, 'before_sha', c.before_sha, 'sha', c.sha,
        'build_id', NEW.id, 'build_name', NEW.name, 'build_stage', NEW.stage, 'build_status', NEW.status,
        'build_created_at', NEW.created_at, 'build_started_at', NEW.started_at,
        'build_finished_at', NEW.finished_at,
        'build_created_at_iso', to_char(NEW.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
        'build_started_at_iso', to_char(NEW.started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
        'build_finished_at_iso', to_char(NEW.finished_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"'),
        'build_duration', extract(epoch FROM NEW.finished_at-NEW.started_at),
        'build_queued_duration', extract(epoch FROM NEW.started_at-NEW.pending_at),
        'build_allow_failure', NEW.allow_failure,
        'build_failure_reason', coalesce(NEW.failure_reason, 'unknown_failure'),
        'pipeline_id', c.id,
        'retries_count', (SELECT count(*) FROM ci_jobs j WHERE j.pipeline_id=c.id AND j.name=NEW.name
                            AND j.retried AND j.id<NEW.id),
        'runner', CASE WHEN r.id IS NOT NULL THEN jsonb_build_object(
            'id', r.id, 'description', r.description, 'runner_type', 'project_type',
            'active', NOT r.paused, 'is_shared', false, 'tags', r.tags) END,
        'project_id', p.api_id, 'project_name', p.owner || ' / ' || coalesce(p.display_name,p.name),
        'user', jsonb_build_object('id', a.api_id, 'username', a.username, 'name', a.username),
        'commit', jsonb_build_object('id', c.id, 'sha', c.sha),
        'repository', jsonb_build_object('name', coalesce(p.display_name,p.name), 'description', p.description,
            'visibility_level', CASE p.visibility WHEN 'public' THEN 20 WHEN 'internal' THEN 10 ELSE 0 END),
        'project', jsonb_build_object('id', p.api_id, 'name', coalesce(p.display_name,p.name),
            'path_with_namespace', p.owner || '/' || p.name, 'default_branch', p.default_branch),
        'environment', CASE WHEN NEW.environment IS NOT NULL THEN jsonb_build_object(
            'name', NEW.environment->'name', 'action', NEW.environment->'action') END
    ) || CASE WHEN parent.id IS NULL THEN '{}'::jsonb ELSE jsonb_build_object(
        'source_pipeline', jsonb_build_object('pipeline_id', parent.id, 'job_id', bridge.id,
            'project', jsonb_build_object('id', p.api_id, 'path_with_namespace', p.owner || '/' || p.name))
    ) END INTO snapshot
    FROM ci_pipelines c JOIN projects p ON p.id=c.project_id
    JOIN accounts a ON a.username=coalesce(NEW.retry_actor,c.actor)
    LEFT JOIN ci_project_runners r ON r.id=NEW.runner_id
    LEFT JOIN ci_jobs bridge ON c.source='parent_pipeline' AND bridge.downstream_pipeline_id=c.id
    LEFT JOIN ci_pipelines parent ON parent.id=bridge.pipeline_id AND parent.project_id=c.project_id
    WHERE c.id=NEW.pipeline_id;

    WITH destinations AS MATERIALIZED (
        SELECT id FROM project_webhooks WHERE project_id=project AND job_events
        ORDER BY id FOR SHARE
    )
    INSERT INTO pipeline_webhook_deliveries(hook_id,event_id,event_type,payload)
        SELECT id,event,'job',snapshot FROM destinations;
    RETURN NEW;
END;
$$;
