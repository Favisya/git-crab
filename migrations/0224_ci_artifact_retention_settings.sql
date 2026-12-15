CREATE TABLE ci_artifact_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    keep_latest_artifact boolean NOT NULL DEFAULT true,
    default_artifacts_expire_in text NOT NULL DEFAULT '30 days'
);
INSERT INTO ci_artifact_settings DEFAULT VALUES;

ALTER TABLE projects ADD COLUMN keep_latest_artifact boolean NOT NULL DEFAULT true;
ALTER TABLE ci_pipelines ADD COLUMN keep_latest_artifact boolean NOT NULL DEFAULT true;

CREATE INDEX push_events_deleted_ref
    ON push_events(project_id, branch, tag, created_at)
    WHERE new_oid IS NULL AND old_oid IS NOT NULL;

DROP INDEX ci_pipelines_successful_artifact_ref;
CREATE INDEX ci_pipelines_successful_artifact_ref
    ON ci_pipelines(project_id, coalesce(merge_request_ref, branch), id DESC)
    WHERE status='success';

CREATE OR REPLACE FUNCTION forge_ci_artifacts_released(pipeline_id bigint) RETURNS boolean
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE parents(id, project_id, branch, tag, child_depth, status,
                           keep_latest_artifact, push_receipt, created_at, effective_ref) AS (
        SELECT id, project_id, branch, tag, child_depth, status,
               keep_latest_artifact, push_receipt, created_at, coalesce(merge_request_ref, branch)
        FROM ci_pipelines WHERE id=pipeline_id
        UNION ALL
        SELECT p.id, p.project_id, p.branch, p.tag, p.child_depth, p.status,
               p.keep_latest_artifact, p.push_receipt, p.created_at, coalesce(p.merge_request_ref, p.branch)
        FROM parents child
        JOIN ci_jobs bridge ON bridge.downstream_pipeline_id=child.id
        JOIN ci_pipelines p ON p.id=bridge.pipeline_id
        WHERE p.project_id=child.project_id AND p.child_depth=child.child_depth-1
    )
    SELECT EXISTS (
        SELECT FROM parents root WHERE root.child_depth=0 AND (
            NOT root.keep_latest_artifact OR EXISTS (
                SELECT FROM push_events deleted
                WHERE deleted.project_id=root.project_id AND deleted.branch=root.branch
                  AND root.effective_ref=root.branch
                  AND deleted.tag=root.tag AND deleted.new_oid IS NULL AND deleted.old_oid IS NOT NULL
                  AND deleted.created_at>=coalesce(
                      (SELECT pushed.created_at FROM push_events pushed WHERE pushed.receipt=root.push_receipt),
                      root.created_at
                  )
            ) OR EXISTS (
                SELECT FROM ci_pipelines newer
                WHERE newer.project_id=root.project_id AND newer.branch=root.branch AND newer.tag=root.tag
                  AND coalesce(newer.merge_request_ref, newer.branch)=root.effective_ref
                  AND newer.id>root.id AND newer.child_depth=0
                  AND newer.status IN ('success','failed','canceled','skipped','manual')
                  AND root.status IN ('success','failed','canceled','skipped','manual')
                  AND (root.status<>'success' OR newer.status='success')
            )
        )
    );
$$;
