ALTER TABLE ci_jobs ADD COLUMN bridge_strategy text;
UPDATE ci_jobs SET bridge_strategy='mirror' WHERE bridge_mirror;
ALTER TABLE ci_jobs DROP COLUMN bridge_mirror,
    ADD CHECK (bridge_strategy IS NULL OR (bridge_strategy IN ('mirror','depend') AND bridge_path IS NOT NULL)),
    ADD CHECK (NOT bridge_canceled OR bridge_strategy IS NOT NULL);
CREATE INDEX ci_waiting_bridges ON ci_jobs(pipeline_id,downstream_pipeline_id)
    WHERE bridge_strategy IS NOT NULL AND downstream_pipeline_id IS NOT NULL AND NOT retried AND NOT bridge_canceled;
