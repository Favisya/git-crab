ALTER TABLE ci_jobs
    ADD COLUMN bridge_mirror boolean NOT NULL DEFAULT false,
    ADD COLUMN bridge_canceled boolean NOT NULL DEFAULT false,
    ADD CHECK (NOT bridge_mirror OR bridge_path IS NOT NULL),
    ADD CHECK (NOT bridge_canceled OR bridge_mirror);
CREATE INDEX ci_mirror_bridges ON ci_jobs(pipeline_id,downstream_pipeline_id)
    WHERE bridge_mirror AND downstream_pipeline_id IS NOT NULL AND NOT retried AND NOT bridge_canceled;
