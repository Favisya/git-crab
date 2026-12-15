ALTER TABLE personal_todos
    ADD COLUMN action text NOT NULL DEFAULT 'marked',
    ADD COLUMN author_name text REFERENCES accounts(username) ON DELETE CASCADE;
UPDATE personal_todos SET author_name=username;
ALTER TABLE personal_todos ALTER COLUMN author_name SET NOT NULL;

-- A manual reminder and an assignment are distinct pending actions on a target.
DROP INDEX todo_pending_issue;
DROP INDEX todo_pending_review;
CREATE UNIQUE INDEX todo_pending_issue ON personal_todos(username,project_id,issue_iid,action)
    WHERE done_at IS NULL AND issue_iid IS NOT NULL;
CREATE UNIQUE INDEX todo_pending_review ON personal_todos(username,project_id,review_iid,action)
    WHERE done_at IS NULL AND review_iid IS NOT NULL;
CREATE INDEX todo_pending_actions ON personal_todos(username,action) WHERE done_at IS NULL;

-- The CE home widget includes authored and assigned MRs in its first tab.
CREATE FUNCTION forge_home_review_candidates(viewer text)
RETURNS TABLE(project_id uuid,id uuid,iid bigint,source_branch text,target_branch text,
              assigned boolean,requested boolean,approved_sha text)
LANGUAGE SQL STABLE AS $$
    SELECT r.project_id,r.id,r.iid,r.source_branch,r.target_branch,
        r.author=viewer OR coalesce(a.member_name,a.owner_name,'')=viewer,
        v.username IS NOT NULL,ap.head_sha
    FROM reviews r JOIN project_access p ON p.id=r.project_id AND p.actor=viewer
    LEFT JOIN review_assignees a ON a.project_id=r.project_id AND a.review_iid=r.iid
    LEFT JOIN review_reviewers v ON v.project_id=r.project_id AND v.review_iid=r.iid AND v.username=viewer
    LEFT JOIN review_approvals ap ON ap.review_id=r.id AND ap.username=v.username
    WHERE r.author=viewer OR coalesce(a.member_name,a.owner_name,'')=viewer OR v.username IS NOT NULL
$$;
