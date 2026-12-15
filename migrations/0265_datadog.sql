ALTER TABLE integration_deliveries DROP CONSTRAINT integration_deliveries_event_type_check,
    ADD CONSTRAINT integration_deliveries_event_type_check CHECK (
        event_type IN ('push','tag_push','pipeline','job','archive_trace','issue','confidential_issue',
                       'merge_request','note','confidential_note')
    );

CREATE OR REPLACE FUNCTION integration_uses_webhook_payload(slug text, event text)
RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT CASE
        WHEN slug='datadog' THEN event IN
            ('push','tag_push','merge_request','note','pipeline','job','archive_trace')
        WHEN slug IN ('jenkins','drone-ci','packagist','buildkite')
            THEN event IN ('push','tag_push','merge_request')
        WHEN slug='teamcity' THEN event IN ('push','merge_request')
        WHEN slug IN ('asana','assembla','pivotaltracker','bamboo','irker') THEN event='push'
        WHEN slug='squash-tm' THEN event IN ('issue','confidential_issue')
        ELSE false
    END
$$;

-- Chat notifications only contain the final status. Datadog instead receives
-- the regular pipeline hook on every status transition, including retries.
CREATE OR REPLACE FUNCTION enqueue_integration_event(target uuid, kind text, snapshot jsonb)
RETURNS void LANGUAGE sql AS $$
    -- Lock in ID order, as for project hooks. A concurrent configuration
    -- change must either clear this row or prevent its insertion.
    WITH destinations AS MATERIALIZED (
        SELECT i.id FROM project_event_integrations(target,kind) selected
        JOIN integrations i ON i.id=selected.id AND i.updated_at=selected.updated_at
        WHERE i.slug <> 'datadog'
        ORDER BY i.id FOR SHARE OF i
    )
    INSERT INTO integration_deliveries(integration_id,project_id,event_type,payload)
    SELECT id,target,kind,snapshot FROM destinations
$$;

CREATE FUNCTION pipeline_hook_builds(target_pipeline bigint, include_retries boolean)
RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT coalesce((
      SELECT jsonb_agg(jsonb_build_object(
        'id', j.id, 'name', j.name, 'stage', j.stage, 'status', j.status,
        'created_at', j.created_at, 'started_at', j.started_at, 'finished_at', j.finished_at,
        'allow_failure', j.allow_failure, 'manual', j.manual_job
      ) ORDER BY j.id)
      FROM ci_jobs j WHERE j.pipeline_id=target_pipeline AND (include_retries OR NOT j.retried) AND j.bridge_includes IS NULL
    ), '[]'::jsonb)
$$;

CREATE OR REPLACE FUNCTION enqueue_pipeline_webhook() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    snapshot jsonb;
    event uuid;
    datadog boolean;
BEGIN
    IF TG_OP = 'UPDATE' AND NEW.status IS NOT DISTINCT FROM OLD.status THEN
        RETURN NEW;
    END IF;
    SELECT EXISTS (SELECT FROM project_event_integrations(NEW.project_id,'pipeline')
                   WHERE slug='datadog') INTO datadog;
    IF NOT datadog AND NOT EXISTS (
        SELECT FROM project_webhooks WHERE project_id=NEW.project_id AND pipeline_events
    ) THEN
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
        'builds', pipeline_hook_builds(NEW.id,false)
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
    IF datadog THEN
        PERFORM enqueue_integration_event(NEW.project_id,'pipeline',NULL,
            snapshot || jsonb_build_object('builds', pipeline_hook_builds(NEW.id,true)));
    END IF;
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION enqueue_job_webhook() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    project uuid;
    snapshot jsonb;
    event uuid;
    datadog boolean;
BEGIN
    IF NEW.bridge_includes IS NOT NULL OR
       (TG_OP = 'UPDATE' AND (NEW.status IS NOT DISTINCT FROM OLD.status OR
          NEW.status NOT IN ('pending', 'running', 'success', 'failed', 'canceled')))
    THEN
        RETURN NEW;
    END IF;

    SELECT project_id INTO project FROM ci_pipelines WHERE id=NEW.pipeline_id;
    SELECT EXISTS (SELECT FROM project_event_integrations(project,'job')
                   WHERE slug='datadog') INTO datadog;
    IF NOT datadog AND NOT EXISTS (
        SELECT FROM project_webhooks WHERE project_id=project AND job_events
    ) THEN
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
    IF datadog THEN
        PERFORM enqueue_integration_event(project,'job',NULL,snapshot);
        -- A trace notification is metadata only. The receiver must authenticate
        -- independently to read the trace using the regular project API.
        IF NEW.status IN ('success','failed','canceled') AND octet_length(NEW.trace)>0 THEN
            PERFORM enqueue_integration_event(project,'archive_trace',NULL,jsonb_build_object(
                'object_kind','archive_trace','build_id',NEW.id,'pipeline_id',NEW.pipeline_id,
                'project',snapshot->'project'));
        END IF;
    END IF;
    RETURN NEW;
END;
$$;

CREATE OR REPLACE FUNCTION revoke_public_issue_deliveries() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM integration_deliveries
    WHERE project_id=NEW.project_id AND event_type IN ('issue','note')
        AND ((payload->>'target'='issue' AND payload->>'iid'=NEW.iid::text)
          OR (event_type='note' AND payload#>>'{issue,iid}'=NEW.iid::text)
          OR (event_type='issue' AND payload#>>'{object_attributes,iid}'=NEW.iid::text));
    RETURN NEW;
END;
$$;
