ALTER TABLE namespaces ADD COLUMN archived boolean NOT NULL DEFAULT false,
    ADD COLUMN created_at timestamptz, ADD COLUMN updated_at timestamptz, ADD COLUMN setup_for_company boolean, ADD COLUMN jobs_to_be_done text;
-- Existing namespaces were created before their timestamp was recorded.
ALTER TABLE namespaces ALTER COLUMN created_at SET DEFAULT now(), ALTER COLUMN updated_at SET DEFAULT now();
CREATE FUNCTION forge_touch_namespace() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW IS DISTINCT FROM OLD THEN NEW.updated_at = clock_timestamp(); END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER touch_group_metadata BEFORE UPDATE ON namespaces FOR EACH ROW EXECUTE FUNCTION forge_touch_namespace();
CREATE INDEX archived_group_namespaces ON namespaces(id) WHERE archived;
CREATE FUNCTION forge_group_archived(group_id bigint) RETURNS boolean LANGUAGE SQL STABLE AS $$
    SELECT EXISTS(SELECT FROM namespaces n JOIN namespaces ancestor ON ancestor.id=ANY(n.traversal_ids)
        WHERE n.id=group_id AND ancestor.archived)
$$;

ALTER TABLE namespaces DROP CONSTRAINT namespaces_visibility_check,
    ADD CONSTRAINT namespaces_visibility_check CHECK (visibility IN ('private','internal','public'));
ALTER TABLE projects DROP CONSTRAINT projects_visibility_check,
    ADD CONSTRAINT projects_visibility_check CHECK (visibility IN ('private','internal','public'));
CREATE OR REPLACE FUNCTION forge_project_visibility_for(namespace_path text, requested text) RETURNS text
LANGUAGE SQL STABLE AS $$
    SELECT CASE WHEN n.kind='group' AND n.visibility='private' THEN 'private'
        WHEN n.kind='group' AND n.visibility='internal' AND requested='public' THEN 'internal'
        ELSE requested END FROM namespaces n WHERE n.full_path=namespace_path
$$;
CREATE OR REPLACE FUNCTION forge_readable_projects(viewer text) RETURNS SETOF project_access
LANGUAGE SQL STABLE AS $$
    SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,viewer,coalesce(a.role,'reader'),
           coalesce(p.display_name,p.name),p.description,p.require_resolved_discussions,
           p.namespace_id,a.direct_level,a.group_level,p.squash_option,p.merge_method,p.visibility
    FROM projects p LEFT JOIN project_access a ON a.id=p.id AND a.actor=viewer
    WHERE p.ready AND (p.visibility='public' OR a.id IS NOT NULL OR (p.visibility='internal' AND EXISTS(SELECT FROM accounts WHERE username=viewer)))
$$;
