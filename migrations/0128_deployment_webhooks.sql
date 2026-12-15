ALTER TABLE project_webhooks ADD COLUMN deployment_events boolean NOT NULL DEFAULT false;

ALTER TABLE pipeline_webhook_deliveries DROP CONSTRAINT pipeline_webhook_deliveries_event_type_check,
    ADD CHECK (event_type IN ('pipeline', 'job', 'deployment'));

CREATE FUNCTION enqueue_deployment_webhook(attempt bigint, successful boolean) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    project uuid;
    snapshot jsonb;
    event uuid;
BEGIN
    SELECT project_id INTO project FROM ci_deployments WHERE job_id=attempt;
    IF NOT EXISTS (SELECT FROM project_webhooks WHERE project_id=project AND deployment_events) THEN
        RETURN;
    END IF;

    SELECT jsonb_build_object(
        'object_kind', 'deployment', 'status', d.status, 'status_changed_at', d.updated_at,
        'deployment_id', d.id, 'deployable_id', d.job_id, 'ref', d.ref,
        'environment', e.name, 'environment_slug', e.slug, 'environment_tier', e.tier,
        'environment_external_url', e.external_url, 'short_sha', left(d.sha, 8),
        'project', jsonb_build_object('id', p.api_id, 'name', coalesce(p.display_name,p.name),
            'description', p.description, 'namespace', n.name, 'default_branch', p.default_branch,
            'visibility_level', CASE p.visibility WHEN 'public' THEN 20 WHEN 'internal' THEN 10 ELSE 0 END,
            'path_with_namespace', p.owner || '/' || p.name),
        'user', jsonb_build_object('id', a.api_id, 'name', a.username, 'username', a.username),
        'sha', d.sha
    ) INTO snapshot
    FROM ci_deployment_details d JOIN ci_environments e ON e.id=d.environment_id
    JOIN projects p ON p.id=d.project_id JOIN namespaces n ON n.id=p.namespace_id
    JOIN accounts a ON a.username=d.actor
    WHERE d.job_id=attempt AND d.status IN ('running','blocked','success','failed','canceled')
      AND (d.status='success')=successful;
    IF snapshot IS NULL THEN
        RETURN;
    END IF;

    event := gen_random_uuid();
    WITH destinations AS MATERIALIZED (
        SELECT id FROM project_webhooks WHERE project_id=project AND deployment_events
        ORDER BY id FOR SHARE
    )
    INSERT INTO pipeline_webhook_deliveries(hook_id,event_id,event_type,payload)
        SELECT id,event,'deployment',snapshot FROM destinations;
END;
$$;

CREATE FUNCTION enqueue_deployment_transition() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'ci_deployments' THEN
        PERFORM enqueue_deployment_webhook(NEW.job_id, false);
    ELSE
        PERFORM enqueue_deployment_webhook(NEW.id, false);
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER deployment_webhook_after_insert AFTER INSERT ON ci_deployments
    FOR EACH ROW EXECUTE FUNCTION enqueue_deployment_transition();

CREATE TRIGGER deployment_webhook_after_job_change AFTER UPDATE OF status ON ci_jobs
    FOR EACH ROW WHEN (NEW.status IS DISTINCT FROM OLD.status
        AND NEW.status IN ('manual','running','failed','canceled')
        AND NOT (OLD.status='canceling' AND NEW.status='running')
        AND NEW.environment_id IS NOT NULL AND NEW.environment->>'action'='start')
    EXECUTE FUNCTION enqueue_deployment_transition();
