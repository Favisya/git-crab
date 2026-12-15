ALTER TABLE projects ADD COLUMN issues_access_level text NOT NULL DEFAULT 'enabled'
    CHECK (issues_access_level IN ('disabled','private','enabled'));

-- Callers also check project visibility. Membership includes Guests, nested
-- groups, and revocation without relying on a previously loaded role.
CREATE FUNCTION forge_issues_available(pid uuid, viewer text) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT EXISTS(
        SELECT FROM projects p WHERE p.id=pid AND p.ready AND
        (p.issues_access_level='enabled' OR (p.issues_access_level='private'
            AND EXISTS(SELECT FROM project_membership m WHERE m.id=pid AND m.actor=viewer)))
    )
$$;

-- Project.openIssuesCount and the REST project summary use CE's shared
-- non-confidential count. A sidebar has a separate per-user counter.
CREATE FUNCTION forge_project_open_issues_count(pid uuid, viewer text) RETURNS bigint
LANGUAGE SQL STABLE AS $$
    SELECT CASE WHEN forge_issues_available(pid,viewer) THEN
        (SELECT count(*) FROM issues WHERE project_id=pid AND NOT is_closed AND NOT confidential)
    END
$$;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
           i.author_id,i.closer_id,i.note_count+CASE WHEN forge_can_read_internal_issue_notes(viewer,pid)
               THEN (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND n.internal) ELSE 0 END,
           i.labels,i.assignee_name,i.assignee_id,i.milestone_id,i.milestone_title,i.milestone,
           i.is_closed,i.due_date,i.confidential,i.upvotes,i.downvotes,i.issue_type,i.discussion_locked,i.description_is_null
    FROM issue_details i JOIN forge_visible_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND forge_issues_available(pid,viewer)
      AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=15)
$$;
