ALTER TABLE projects ADD COLUMN api_id bigint GENERATED ALWAYS AS IDENTITY UNIQUE;
ALTER TABLE projects ADD COLUMN default_branch text NOT NULL DEFAULT 'main';
CREATE UNIQUE INDEX accounts_token_digest ON accounts(token_digest);

CREATE VIEW project_access AS
SELECT id, api_id, name, owner, default_branch, owner AS actor, 'owner'::text AS role
FROM projects WHERE ready
UNION ALL
SELECT p.id, p.api_id, p.name, p.owner, p.default_branch, m.username, m.role
FROM projects p JOIN members m ON m.project_id=p.id
WHERE p.ready AND m.username<>p.owner;
