CREATE TABLE work_item_parent_links (
    child_id bigint PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
    parent_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    linked_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK (child_id <> parent_id)
);
CREATE INDEX work_item_children ON work_item_parent_links(parent_id, linked_at DESC, child_id DESC);

-- NULL means the discussion has never been locked. An explicit unlock returns false.
ALTER TABLE issues ADD COLUMN discussion_locked boolean;
-- Existing issues, Markdown and search keep their non-null text. The REST
-- response distinguishes "never supplied" and an explicitly empty string.
ALTER TABLE issues ADD COLUMN description_is_null boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT issue_description_null_check CHECK (NOT description_is_null OR description='');

CREATE OR REPLACE VIEW issue_details AS
SELECT a.*,i.milestone_id,m.title AS milestone_title,m.data AS milestone,
    i.is_closed,i.due_date,i.confidential,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsup') AS upvotes,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsdown') AS downvotes,
    i.issue_type,i.discussion_locked,i.description_is_null
FROM assigned_issues a JOIN issues i ON i.id=a.id LEFT JOIN milestone_details m ON m.id=i.milestone_id;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
           i.author_id,i.closer_id,i.note_count+CASE WHEN forge_can_read_internal_issue_notes(viewer,pid)
               THEN (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND n.internal) ELSE 0 END,
           i.labels,i.assignee_name,i.assignee_id,i.milestone_id,i.milestone_title,i.milestone,
           i.is_closed,i.due_date,i.confidential,i.upvotes,i.downvotes,i.issue_type,i.discussion_locked,i.description_is_null
    FROM issue_details i JOIN forge_visible_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=15)
$$;
