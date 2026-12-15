ALTER TABLE members DROP CONSTRAINT members_role_check;
ALTER TABLE members ADD CHECK (role IN ('reader','writer','maintainer'));
ALTER TABLE group_members DROP CONSTRAINT group_members_access_level_check;
ALTER TABLE group_members ADD CHECK(access_level IN (20,30,40,50));

CREATE OR REPLACE VIEW project_grants AS
SELECT p.id,p.owner AS actor,50 AS direct_level,NULL::integer AS group_level FROM projects p
JOIN namespaces n ON p.namespace_id=n.id WHERE n.kind='user' AND p.ready
UNION ALL
SELECT p.id,m.username,CASE m.role WHEN 'maintainer' THEN 40 WHEN 'writer' THEN 30 ELSE 20 END,NULL
FROM projects p JOIN members m ON m.project_id=p.id WHERE p.ready
UNION ALL
SELECT p.id,a.actor,NULL,a.access_level FROM projects p
JOIN namespaces n ON n.id=p.namespace_id AND n.kind='group'
JOIN namespace_access a ON a.namespace_id=n.id WHERE p.ready;
CREATE OR REPLACE VIEW project_access AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level) WHEN 50 THEN 'owner' WHEN 40 THEN 'maintainer' WHEN 30 THEN 'writer' ELSE 'reader' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;
