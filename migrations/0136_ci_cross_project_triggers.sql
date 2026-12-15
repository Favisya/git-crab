ALTER TABLE ci_pipelines
    DROP CONSTRAINT ci_pipelines_source_check,
    ADD CONSTRAINT ci_pipelines_source_check
        CHECK (source IN ('push','api','web','schedule','parent_pipeline','trigger','pipeline'));

ALTER TABLE ci_jobs
    DROP CONSTRAINT ci_jobs_bridge_includes_check,
    ADD CONSTRAINT ci_jobs_bridge_includes_check
        CHECK (CASE jsonb_typeof(bridge_includes)
            WHEN 'array' THEN jsonb_array_length(bridge_includes) BETWEEN 1 AND 3
            WHEN 'object' THEN coalesce(jsonb_typeof(bridge_includes->'project')='string',false)
            ELSE bridge_includes IS NULL
        END);
