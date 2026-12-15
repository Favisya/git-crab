-- Destinations and credentials stay encrypted in integrations. The queue
-- stores only the event and progress through the configured channel list.
CREATE TABLE integration_deliveries (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    integration_id bigint NOT NULL REFERENCES integrations(id) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    event_type text NOT NULL CHECK (event_type IN ('push', 'tag_push', 'pipeline')),
    payload jsonb NOT NULL,
    event_id uuid NOT NULL DEFAULT gen_random_uuid(),
    channel_index integer NOT NULL DEFAULT 0,
    attempts smallint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    available_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX integration_delivery_ready ON integration_deliveries(available_at,id);
CREATE INDEX integration_delivery_fifo ON integration_deliveries(integration_id,id);
CREATE INDEX integration_delivery_project ON integration_deliveries(project_id);

CREATE FUNCTION clear_integration_deliveries() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    -- Invalidate inherited deliveries when a project or a subgroup overrides
    -- the destination, even if it later restores inheritance before a retry.
    DELETE FROM integration_deliveries d USING integrations src
    WHERE src.id=d.integration_id AND src.slug=NEW.slug AND (
        src.id=NEW.id OR d.project_id=NEW.project_id OR (
            NEW.group_id IS NOT NULL AND src.group_id IS NOT NULL
            AND EXISTS (SELECT FROM projects p JOIN namespaces n ON n.id=p.namespace_id
                        WHERE p.id=d.project_id AND NEW.group_id=ANY(n.traversal_ids))
            AND NOT EXISTS (SELECT FROM project_event_integrations(d.project_id,d.event_type)
                            WHERE id=src.id)
        )
    );
    RETURN NEW;
END;
$$;
CREATE TRIGGER integration_settings_changed
    AFTER INSERT OR UPDATE OF updated_at ON integrations
    FOR EACH ROW EXECUTE FUNCTION clear_integration_deliveries();

CREATE FUNCTION enqueue_integration_event(target uuid, kind text, snapshot jsonb)
RETURNS void LANGUAGE sql AS $$
    -- Lock in ID order, as for project hooks. A concurrent configuration
    -- change must either clear this row or prevent its insertion.
    WITH destinations AS MATERIALIZED (
        SELECT i.id FROM project_event_integrations(target,kind) selected
        JOIN integrations i ON i.id=selected.id AND i.updated_at=selected.updated_at
        ORDER BY i.id FOR SHARE OF i
    )
    INSERT INTO integration_deliveries(integration_id,project_id,event_type,payload)
    SELECT id,target,kind,snapshot FROM destinations
$$;

-- A retry reuses its pipeline ID. Preserve the last result across pending
-- and running so that repeated failures don't look like a new broken ref.
ALTER TABLE ci_pipelines ADD COLUMN previous_terminal_status text;

CREATE FUNCTION remember_pipeline_result() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.previous_terminal_status := OLD.status;
    RETURN NEW;
END;
$$;
CREATE TRIGGER pipeline_retry_result
    BEFORE UPDATE OF status ON ci_pipelines
    FOR EACH ROW WHEN (OLD.status IN ('success','failed') AND OLD.status<>NEW.status)
    EXECUTE FUNCTION remember_pipeline_result();

CREATE FUNCTION enqueue_pipeline_integration() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    snapshot jsonb;
    previous text;
BEGIN
    IF (TG_OP='UPDATE' AND NEW.status IS NOT DISTINCT FROM OLD.status)
        OR NOT EXISTS (SELECT FROM project_event_integrations(NEW.project_id,'pipeline'))
    THEN
        RETURN NEW;
    END IF;
    -- As in Ci::Ref, a child or an out-of-order completion cannot break
    -- or fix the ref. Both lookups use ci_pipelines_artifact_ref.
    IF NEW.child_depth=0 AND NOT EXISTS (
        SELECT FROM ci_pipelines c WHERE c.project_id=NEW.project_id
            AND c.branch=NEW.branch AND c.tag=NEW.tag AND c.child_depth=0
            AND c.id>NEW.id AND c.status IN ('failed','success','canceled','skipped')
    ) THEN
        previous := coalesce(NEW.previous_terminal_status, (
            SELECT CASE WHEN c.status IN ('failed','success')
                        THEN c.status ELSE c.previous_terminal_status END
            FROM ci_pipelines c WHERE c.project_id=NEW.project_id
                AND c.branch=NEW.branch AND c.tag=NEW.tag AND c.child_depth=0
                AND c.id<NEW.id AND (c.status IN ('failed','success') OR c.previous_terminal_status IS NOT NULL)
            ORDER BY c.id DESC LIMIT 1
        ));
    END IF;
    SELECT jsonb_build_object(
        'ref', NEW.branch, 'tag', NEW.tag, 'protected', NEW.protected_ref,
        'default_branch', p.default_branch, 'name', coalesce(p.display_name,p.name),
        'namespace', n.name, 'path', p.owner || '/' || p.name,
        'username', a.username, 'user', coalesce(a.display_name,a.username), 'user_id', a.api_id,
        'pipeline_id', NEW.id, 'status', NEW.status, 'sha', NEW.sha,
        'commit_title', (SELECT commit_title FROM push_events WHERE receipt=NEW.push_receipt),
        'duration', greatest(0,floor(extract(epoch FROM NEW.updated_at - NEW.created_at))),
        'finished_at', floor(extract(epoch FROM NEW.updated_at)),
        'previous_status', previous,
        'failed_jobs', coalesce((
            SELECT jsonb_agg(jsonb_build_object('id', j.id, 'name', j.name, 'stage', j.stage)
                             ORDER BY j.id DESC)
            FROM ci_commit_statuses j WHERE j.pipeline_id=NEW.id AND j.status='failed'
                AND NOT j.retried AND j.bridge_includes IS NULL
        ),'[]'::jsonb)
    ) INTO snapshot
    FROM projects p JOIN namespaces n ON n.id=p.namespace_id
    JOIN accounts a ON a.username=NEW.actor WHERE p.id=NEW.project_id;
    PERFORM enqueue_integration_event(NEW.project_id,'pipeline',snapshot);
    RETURN NEW;
END;
$$;

CREATE TRIGGER pipeline_integration_after_change
    AFTER INSERT OR UPDATE OF status ON ci_pipelines
    FOR EACH ROW WHEN (NOT NEW.imported_history AND NEW.status IN ('success','failed'))
    EXECUTE FUNCTION enqueue_pipeline_integration();
