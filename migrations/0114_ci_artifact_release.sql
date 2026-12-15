CREATE FUNCTION forge_ci_artifacts_released(pipeline_id bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE parents(id, project_id, branch, tag, child_depth, status) AS (
        SELECT id, project_id, branch, tag, child_depth, status
        FROM ci_pipelines WHERE id=pipeline_id
        UNION ALL
        SELECT p.id, p.project_id, p.branch, p.tag, p.child_depth, p.status
        FROM parents child
        JOIN ci_jobs bridge ON bridge.downstream_pipeline_id=child.id
        JOIN ci_pipelines p ON p.id=bridge.pipeline_id
        WHERE p.project_id=child.project_id AND p.child_depth=child.child_depth-1
    )
    SELECT EXISTS (
        SELECT FROM parents root
        JOIN ci_pipelines newer ON newer.project_id=root.project_id
            AND newer.branch=root.branch AND newer.tag=root.tag AND newer.id>root.id
        WHERE root.child_depth=0 AND newer.child_depth=0
        AND newer.status IN ('success','failed','canceled','skipped','manual')
        AND root.status IN ('success','failed','canceled','skipped','manual')
        AND (root.status<>'success' OR newer.status='success')
    );
$$;
