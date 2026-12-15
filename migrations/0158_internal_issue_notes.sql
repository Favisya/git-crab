ALTER TABLE issue_notes ADD COLUMN internal boolean NOT NULL DEFAULT false;

CREATE FUNCTION forge_can_read_internal_issue_notes(viewer text, pid uuid) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT EXISTS(SELECT FROM project_access a WHERE a.id=pid AND a.actor=viewer
        AND greatest(a.direct_level,a.group_level)>=20)
$$;

-- Issue views without a viewer expose only the ordinary note count.
CREATE OR REPLACE VIEW issue_core AS
SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
       a.api_id AS author_id,c.api_id AS closer_id,
       (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND NOT n.internal) AS note_count
FROM issues i JOIN accounts a ON a.username=i.author
LEFT JOIN accounts c ON c.username=i.closed_by;

CREATE OR REPLACE VIEW issue_note_details AS
SELECT n.id,n.issue_id,n.author,n.body,n.created_at,n.updated_at,a.api_id AS author_id
FROM issue_notes n JOIN accounts a ON a.username=n.author
WHERE NOT n.internal;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
           i.author_id,i.closer_id,i.note_count+CASE WHEN forge_can_read_internal_issue_notes(viewer,pid)
               THEN (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND n.internal) ELSE 0 END,
           i.labels,i.assignee_name,i.assignee_id,i.milestone_id,i.milestone_title,i.milestone,
           i.is_closed,i.due_date,i.confidential,i.upvotes,i.downvotes
    FROM issue_details i JOIN forge_readable_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=20)
$$;

CREATE OR REPLACE VIEW issue_activity AS
SELECT id,issue_id,author,body,created_at,updated_at,false AS system,internal FROM issue_notes
UNION ALL
SELECT -id,issue_id,author,state,created_at,created_at,true,false FROM issue_state_events;
