ALTER TABLE projects ADD COLUMN display_name text;
ALTER TABLE projects ADD COLUMN description text NOT NULL DEFAULT '';
ALTER TABLE projects ADD COLUMN seed_readme boolean NOT NULL DEFAULT false;

CREATE OR REPLACE VIEW project_access AS
SELECT id, api_id, name, owner, default_branch, owner AS actor, 'owner'::text AS role,
       coalesce(display_name,name) AS display_name, description
FROM projects WHERE ready
UNION ALL
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,m.username,m.role,
       coalesce(p.display_name,p.name),p.description
FROM projects p JOIN members m ON m.project_id=p.id
WHERE p.ready AND m.username<>p.owner;
