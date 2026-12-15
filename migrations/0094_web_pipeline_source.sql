ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_source_check,
    DROP CONSTRAINT ci_pipelines_check,
    ADD CONSTRAINT ci_pipelines_source_check CHECK (source IN ('push','api','web')),
    ADD CONSTRAINT ci_pipelines_push_source_check
        CHECK ((source='push' AND push_receipt IS NOT NULL AND checkout_id=push_receipt)
            OR (source IN ('api','web') AND push_receipt IS NULL));
