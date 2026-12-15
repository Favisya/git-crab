ALTER TABLE projects ADD COLUMN squash_option text NOT NULL DEFAULT 'default_off'
    CHECK (squash_option IN ('never','always','default_on','default_off'));
ALTER TABLE reviews ADD COLUMN squash boolean NOT NULL DEFAULT false;
UPDATE reviews r SET squash=true FROM gitlab_review_history h
WHERE h.review_id=r.id AND h.squash_sha IS NOT NULL;

CREATE OR REPLACE VIEW project_access AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level) WHEN 50 THEN 'owner' WHEN 40 THEN 'maintainer' WHEN 30 THEN 'writer' ELSE 'reader' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level,p.squash_option
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;

CREATE OR REPLACE VIEW review_details AS
SELECT r.id,r.project_id,r.author,r.title,r.source_branch,r.target_branch,r.created_at,
    r.api_id,r.iid,r.description,r.milestone_id,a.api_id AS author_id,m.title AS milestone_title,m.data AS milestone,
    member.api_id AS assignee_id,member.username AS assignee_name,
    ARRAY(SELECT l.name FROM review_labels x JOIN project_labels l ON l.id=x.label_id
          WHERE x.project_id=r.project_id AND x.review_iid=r.iid ORDER BY l.name COLLATE "C") AS labels,
    r.remove_source_branch,r.squash
FROM reviews r JOIN accounts a ON a.username=r.author
LEFT JOIN milestone_details m ON m.id=r.milestone_id
LEFT JOIN review_assignees x ON x.project_id=r.project_id AND x.review_iid=r.iid
LEFT JOIN accounts member ON member.username=coalesce(x.member_name,x.owner_name)
    AND EXISTS(SELECT FROM project_access p WHERE p.id=x.project_id AND p.actor=member.username);
