ALTER TABLE issues ADD COLUMN issue_type text NOT NULL DEFAULT 'issue'
    CHECK (issue_type IN ('issue', 'task', 'incident'));

CREATE OR REPLACE VIEW issue_details AS
SELECT a.*,i.milestone_id,m.title AS milestone_title,m.data AS milestone,
    i.is_closed,i.due_date,i.confidential,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsup') AS upvotes,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsdown') AS downvotes,
    i.issue_type
FROM assigned_issues a JOIN issues i ON i.id=a.id LEFT JOIN milestone_details m ON m.id=i.milestone_id;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
           i.author_id,i.closer_id,i.note_count+CASE WHEN forge_can_read_internal_issue_notes(viewer,pid)
               THEN (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND n.internal) ELSE 0 END,
           i.labels,i.assignee_name,i.assignee_id,i.milestone_id,i.milestone_title,i.milestone,
           i.is_closed,i.due_date,i.confidential,i.upvotes,i.downvotes,i.issue_type
    FROM issue_details i JOIN forge_visible_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=20)
$$;

CREATE OR REPLACE VIEW issue_activity AS
SELECT n.id,n.issue_id,n.author,n.body,n.created_at,n.updated_at,false AS system,n.internal,n.discussion_id,
       CASE WHEN n.thread_id IS NULL THEN n.id ELSE (
           SELECT r.id FROM issue_discussion_notes r
           WHERE r.issue_id=n.issue_id AND r.discussion_id=n.discussion_id AND r.internal=n.internal
           ORDER BY r.id LIMIT 1
       ) END AS discussion_root_id
FROM issue_discussion_notes n
UNION ALL
SELECT -id,issue_id,author,state,created_at,created_at,true,false,NULL::text,NULL::bigint FROM issue_state_events;

ALTER TABLE project_uploads ADD COLUMN internal_issue_id bigint REFERENCES issues(id) ON DELETE CASCADE;
CREATE INDEX project_uploads_internal_issue ON project_uploads(internal_issue_id)
    WHERE internal_issue_id IS NOT NULL;

CREATE FUNCTION forge_can_read_issue_upload(viewer text, pid uuid, issue bigint) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT issue IS NULL OR (
        forge_can_read_internal_issue_notes(viewer,pid)
        AND EXISTS(SELECT FROM forge_readable_issues(viewer,pid) i WHERE i.id=$3)
    )
$$;
