-- Recheck the account and project lifecycle on every read, retry and reply.
CREATE OR REPLACE FUNCTION forge_thread_visible(viewer text,pid uuid,issue bigint,review bigint,note bigint)
RETURNS boolean LANGUAGE SQL STABLE AS $$
    SELECT EXISTS(
        SELECT FROM accounts a JOIN projects p ON p.id=pid
        WHERE a.username=viewer AND NOT a.blocked AND p.ready
          AND p.deletion_marked_at IS NULL AND NOT forge_group_pending_deletion(p.namespace_id)
    ) AND CASE WHEN issue IS NOT NULL THEN
        EXISTS(SELECT FROM forge_readable_issues(viewer,pid) i WHERE i.iid=issue AND
            (note IS NULL OR EXISTS(SELECT FROM issue_notes n WHERE n.id=note AND n.issue_id=i.id
               AND (NOT n.internal OR forge_can_read_internal_issue_notes(viewer,pid)))))
        ELSE EXISTS(SELECT FROM forge_readable_projects(viewer) p JOIN reviews r ON r.project_id=p.id
             WHERE p.id=pid AND r.iid=review AND forge_merge_requests_available(pid,viewer)) END
$$;
