ALTER TABLE reviews ADD COLUMN remove_source_branch boolean NOT NULL DEFAULT false;

CREATE OR REPLACE VIEW review_details AS
SELECT r.id,r.project_id,r.author,r.title,r.source_branch,r.target_branch,r.created_at,
    r.api_id,r.iid,r.description,r.milestone_id,a.api_id AS author_id,m.title AS milestone_title,m.data AS milestone,
    member.api_id AS assignee_id,member.username AS assignee_name,
    ARRAY(SELECT l.name FROM review_labels x JOIN project_labels l ON l.id=x.label_id
          WHERE x.project_id=r.project_id AND x.review_iid=r.iid ORDER BY l.name COLLATE "C") AS labels,
    r.remove_source_branch
FROM reviews r JOIN accounts a ON a.username=r.author
LEFT JOIN milestone_details m ON m.id=r.milestone_id
LEFT JOIN review_assignees x ON x.project_id=r.project_id AND x.review_iid=r.iid
LEFT JOIN accounts member ON member.username=coalesce(x.member_name,x.owner_name);
