ALTER TABLE projects ADD COLUMN require_resolved_discussions boolean NOT NULL DEFAULT false;

CREATE OR REPLACE VIEW project_access AS
SELECT id,api_id,name,owner,default_branch,owner AS actor,'owner'::text AS role,
       coalesce(display_name,name) AS display_name,description,require_resolved_discussions
FROM projects WHERE ready
UNION ALL
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,m.username,m.role,
       coalesce(p.display_name,p.name),p.description,p.require_resolved_discussions
FROM projects p JOIN members m ON m.project_id=p.id WHERE p.ready AND m.username<>p.owner;
