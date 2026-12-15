ALTER TABLE issues ADD COLUMN confidential boolean NOT NULL DEFAULT false;
CREATE TABLE issue_awards (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(issue_id,username,name)
);
CREATE INDEX issue_award_votes ON issue_awards(issue_id,name);
CREATE OR REPLACE VIEW issue_details AS SELECT a.*,i.milestone_id,m.title AS milestone_title,m.data AS milestone,
    i.is_closed,i.due_date,i.confidential,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsup') AS upvotes,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsdown') AS downvotes
    FROM assigned_issues a JOIN issues i ON i.id=a.id LEFT JOIN milestone_details m ON m.id=i.milestone_id;

CREATE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.* FROM issue_details i JOIN forge_readable_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=20)
$$;
