ALTER TABLE projects ADD COLUMN visibility text NOT NULL DEFAULT 'private'
    CHECK (visibility IN ('private','public'));
CREATE INDEX projects_ready_public ON projects(api_id) WHERE ready AND visibility='public';

-- CE limits creation and transfer to the destination namespace's visibility.
CREATE FUNCTION forge_project_visibility_for(namespace_path text, requested text) RETURNS text
LANGUAGE SQL STABLE AS $$
    SELECT CASE WHEN n.kind='group' AND n.visibility='private' THEN 'private' ELSE requested END
    FROM namespaces n WHERE n.full_path=namespace_path
$$;

CREATE FUNCTION forge_project_visibility() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.visibility := forge_project_visibility_for(NEW.owner,NEW.visibility);
    RETURN NEW;
END $$;
CREATE TRIGGER project_visibility BEFORE INSERT OR UPDATE OF owner,visibility ON projects
    FOR EACH ROW EXECUTE FUNCTION forge_project_visibility();

CREATE OR REPLACE VIEW project_access AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level) WHEN 50 THEN 'owner' WHEN 40 THEN 'maintainer' WHEN 30 THEN 'writer' ELSE 'reader' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level,p.squash_option,p.merge_method,p.visibility
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;

-- Evaluate visibility for one viewer without adding public visitors to the membership view.
CREATE FUNCTION forge_readable_projects(viewer text) RETURNS SETOF project_access
LANGUAGE SQL STABLE AS $$
    SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,viewer,coalesce(a.role,'reader'),
           coalesce(p.display_name,p.name),p.description,p.require_resolved_discussions,
           p.namespace_id,a.direct_level,a.group_level,p.squash_option,p.merge_method,p.visibility
    FROM projects p LEFT JOIN project_access a ON a.id=p.id AND a.actor=viewer
    WHERE p.ready AND (p.visibility='public' OR a.id IS NOT NULL)
$$;
