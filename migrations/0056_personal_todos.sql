CREATE TABLE personal_todos (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    issue_iid bigint,
    review_iid bigint,
    created_at timestamptz NOT NULL DEFAULT now(),
    done_at timestamptz,
    CHECK (num_nonnulls(issue_iid,review_iid)=1),
    FOREIGN KEY(project_id,issue_iid) REFERENCES issues(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,review_iid) REFERENCES reviews(project_id,iid) ON DELETE CASCADE
);
CREATE UNIQUE INDEX todo_pending_issue ON personal_todos(username,project_id,issue_iid)
    WHERE done_at IS NULL AND issue_iid IS NOT NULL;
CREATE UNIQUE INDEX todo_pending_review ON personal_todos(username,project_id,review_iid)
    WHERE done_at IS NULL AND review_iid IS NOT NULL;
CREATE INDEX todos_by_user ON personal_todos(username,id DESC);
CREATE INDEX issue_assignments_by_user ON issue_assignees((coalesce(member_name,owner_name)),project_id,issue_iid);
CREATE INDEX review_assignments_by_user ON review_assignees((coalesce(member_name,owner_name)),project_id,review_iid);

CREATE VIEW personal_targets AS
SELECT project_id,'Issue'::text AS kind,id AS target_id,iid,title,description,created_at,'?issue='||iid AS query
FROM issues
UNION ALL
SELECT project_id,'MergeRequest',api_id,iid,title,description,created_at,'?review='||id FROM reviews;
