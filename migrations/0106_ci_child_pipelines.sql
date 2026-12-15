ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_source_check,
    ADD CONSTRAINT ci_pipelines_source_check CHECK (source IN ('push','api','web','schedule','parent_pipeline')),
    ADD COLUMN child_depth smallint NOT NULL DEFAULT 0,
    ADD CHECK ((source = 'parent_pipeline' AND child_depth BETWEEN 1 AND 2)
        OR (source <> 'parent_pipeline' AND child_depth = 0));

ALTER TABLE ci_jobs
    ADD COLUMN bridge_path text,
    ADD COLUMN downstream_pipeline_id bigint REFERENCES ci_pipelines(id) ON DELETE SET NULL,
    ADD CHECK (downstream_pipeline_id IS NULL OR bridge_path IS NOT NULL);
CREATE INDEX ci_pending_bridges ON ci_jobs(id) WHERE bridge_path IS NOT NULL AND status='pending' AND NOT retried;
CREATE UNIQUE INDEX ci_downstream_pipeline_bridge ON ci_jobs(downstream_pipeline_id) WHERE downstream_pipeline_id IS NOT NULL;
