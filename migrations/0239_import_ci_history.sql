ALTER TABLE ci_pipelines ADD COLUMN imported_history boolean NOT NULL DEFAULT false,
    DROP CONSTRAINT ci_pipelines_push_source_check,
    ADD CONSTRAINT ci_imported_pipeline_is_terminal CHECK (
        NOT imported_history OR (
            NOT tag AND status IN ('success', 'failed', 'canceled', 'skipped')
            AND ((source IN ('api', 'push', 'schedule') AND child_depth = 0)
                OR (source = 'parent_pipeline' AND child_depth = 1))
        )
    ),
    ADD CONSTRAINT ci_pipelines_push_source_check CHECK (
        CASE WHEN source = 'push' AND NOT imported_history
            THEN push_receipt IS NOT NULL AND checkout_id = push_receipt
            ELSE push_receipt IS NULL
        END
    );

CREATE TABLE gitlab_ci_pipeline_imports (
    source_instance text NOT NULL,
    source_project bigint NOT NULL REFERENCES gitlab_repository_import_projects(source_id),
    source_partition bigint NOT NULL CHECK (source_partition > 0),
    source_id bigint NOT NULL CHECK (source_id > 0),
    source_digest bytea NOT NULL CHECK (octet_length(source_digest) = 32),
    pipeline_id bigint UNIQUE REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    job_ids jsonb NOT NULL CHECK (jsonb_typeof(job_ids) = 'object'),
    encrypted_variable_snapshot bytea,
    PRIMARY KEY (source_instance, source_project, source_partition, source_id)
);

CREATE FUNCTION forge_live_ci_pipeline(pipeline bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    SELECT EXISTS (SELECT FROM ci_pipelines WHERE id = pipeline AND NOT imported_history)
$$;

DROP TRIGGER pipeline_webhook_after_change ON ci_pipelines;
CREATE TRIGGER pipeline_webhook_after_change
    AFTER INSERT OR UPDATE OF status ON ci_pipelines
    FOR EACH ROW WHEN (NOT NEW.imported_history)
    EXECUTE FUNCTION enqueue_pipeline_webhook();

DROP TRIGGER job_webhook_after_change ON ci_jobs;
CREATE TRIGGER job_webhook_after_change
    AFTER INSERT OR UPDATE OF status ON ci_jobs
    FOR EACH ROW WHEN (forge_live_ci_pipeline(NEW.pipeline_id))
    EXECUTE FUNCTION enqueue_job_webhook();
