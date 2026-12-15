-- CE supports one assignee per issue. Deleting a membership removes its
-- assignments. Re-granting access cannot revive an obsolete assignment.
ALTER TABLE projects ADD UNIQUE(id,owner);
CREATE TABLE issue_assignees (
    project_id uuid NOT NULL,
    issue_iid bigint NOT NULL,
    member_name text,
    owner_name text,
    CHECK (num_nonnulls(member_name,owner_name)=1),
    PRIMARY KEY(project_id,issue_iid),
    FOREIGN KEY(project_id,issue_iid) REFERENCES issues(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,member_name) REFERENCES members(project_id,username) ON DELETE CASCADE,
    FOREIGN KEY(project_id,owner_name) REFERENCES projects(id,owner) ON DELETE CASCADE
);
CREATE INDEX issue_assignees_by_member ON issue_assignees(project_id,member_name);
ALTER VIEW issue_details RENAME TO labeled_issues;
CREATE VIEW issue_details AS SELECT i.*,a.username AS assignee_name,a.api_id AS assignee_id
FROM labeled_issues i LEFT JOIN issue_assignees x ON x.project_id=i.project_id AND x.issue_iid=i.iid
LEFT JOIN accounts a ON a.username=coalesce(x.member_name,x.owner_name);
