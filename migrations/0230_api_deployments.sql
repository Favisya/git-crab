ALTER TABLE ci_deployments
    ALTER COLUMN job_id DROP NOT NULL,
    ADD COLUMN api_ref text,
    ADD COLUMN api_sha text,
    ADD COLUMN api_tag boolean,
    ADD COLUMN api_actor text REFERENCES accounts(username),
    ADD COLUMN api_status text,
    ADD COLUMN api_updated_at timestamptz,
    ADD COLUMN api_finished_at timestamptz,
    ADD COLUMN deleted_at timestamptz,
    ADD CHECK (
        (job_id IS NOT NULL AND
         num_nonnulls(api_ref,api_sha,api_tag,api_actor,api_status,api_updated_at,api_finished_at)=0)
        OR (job_id IS NULL AND num_nonnulls(api_ref,api_sha,api_tag,api_actor,api_status,api_updated_at)=6
            AND api_status IN ('running','success','failed','canceled')
            AND (api_status='running')=(api_finished_at IS NULL))
    );

CREATE OR REPLACE VIEW ci_deployment_details AS
SELECT d.id,d.iid,d.project_id,d.environment_id,d.job_id,
    coalesce(d.api_ref,c.branch) AS ref,coalesce(d.api_sha,c.sha) AS sha,d.created_at,
    coalesce(d.api_updated_at,greatest(d.created_at,j.finished_at,j.started_at,j.pending_at)) AS updated_at,
    coalesce(d.api_finished_at,j.finished_at) AS finished_at,
    coalesce(d.api_actor,j.retry_actor,c.actor) AS actor,
    coalesce(d.api_status,CASE j.status
        WHEN 'manual' THEN 'blocked'
        WHEN 'pending' THEN 'created'
        WHEN 'scheduled' THEN 'created'
        WHEN 'canceling' THEN 'running'
        ELSE j.status
    END) AS status,
    coalesce(d.api_tag,c.tag) AS tag
FROM ci_deployments d LEFT JOIN ci_jobs j ON j.id=d.job_id
LEFT JOIN ci_pipelines c ON c.id=j.pipeline_id
WHERE d.deleted_at IS NULL;

CREATE FUNCTION enqueue_deployment_webhook_by_id(deployment bigint, successful boolean) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    project uuid;
    snapshot jsonb;
    event uuid;
BEGIN
    SELECT project_id INTO project FROM ci_deployments WHERE id=deployment AND deleted_at IS NULL;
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
    WHERE d.id=deployment AND d.status IN ('running','blocked','success','failed','canceled')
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

CREATE OR REPLACE FUNCTION enqueue_deployment_webhook(attempt bigint, successful boolean) RETURNS void LANGUAGE sql AS $$
    SELECT enqueue_deployment_webhook_by_id(id,successful)
    FROM ci_deployments WHERE job_id=attempt;
$$;
