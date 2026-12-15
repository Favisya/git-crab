ALTER TABLE ci_jobs ADD COLUMN bridge_includes jsonb;
UPDATE ci_jobs SET bridge_includes=to_jsonb(bridge_paths) WHERE bridge_paths IS NOT NULL;
ALTER TABLE ci_jobs DROP COLUMN bridge_paths,
    ADD CHECK (downstream_pipeline_id IS NULL OR bridge_includes IS NOT NULL),
    ADD CHECK (bridge_strategy IS NULL OR (bridge_strategy IN ('mirror','depend') AND bridge_includes IS NOT NULL)),
    ADD CHECK (CASE WHEN bridge_includes IS NULL THEN true
                    WHEN jsonb_typeof(bridge_includes)='array' THEN jsonb_array_length(bridge_includes) BETWEEN 1 AND 3
                    ELSE false END);
CREATE INDEX ci_pending_bridges ON ci_jobs(id) WHERE bridge_includes IS NOT NULL AND status='pending' AND NOT retried;
