-- NULL means the export provided no provenance, including pre-286 receipts.
ALTER TABLE gitlab_issue_imports ADD COLUMN imported_from text;
CREATE UNIQUE INDEX gitlab_issue_imports_issue_id ON gitlab_issue_imports(issue_id)
    WHERE issue_id IS NOT NULL;

CREATE OR REPLACE VIEW issue_details AS
SELECT a.*,i.milestone_id,m.title AS milestone_title,m.data AS milestone,
    i.is_closed,i.due_date,i.confidential,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsup') AS upvotes,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsdown') AS downvotes,
    i.issue_type,i.discussion_locked,i.description_is_null,
    CASE WHEN r.issue_id IS NULL THEN 'none' ELSE coalesce(r.imported_from,'gitlab_project') END AS imported_from
FROM assigned_issues a JOIN issues i ON i.id=a.id LEFT JOIN milestone_details m ON m.id=i.milestone_id
LEFT JOIN gitlab_issue_imports r ON r.target_project=i.project_id AND r.issue_id=i.id;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
           i.author_id,i.closer_id,i.note_count+CASE WHEN forge_can_read_internal_issue_notes(viewer,pid)
               THEN (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND n.internal) ELSE 0 END,
           i.labels,i.assignee_name,i.assignee_id,i.milestone_id,i.milestone_title,i.milestone,
           i.is_closed,i.due_date,i.confidential,i.upvotes,i.downvotes,i.issue_type,i.discussion_locked,i.description_is_null,
           i.imported_from
    FROM issue_details i JOIN forge_visible_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND forge_issues_available(pid,viewer)
      AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=15)
$$;
