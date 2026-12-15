ALTER TABLE accounts ADD COLUMN external boolean DEFAULT false;

CREATE FUNCTION forge_can_read_internal(viewer text) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT EXISTS(SELECT FROM accounts WHERE username=viewer AND external IS DISTINCT FROM true)
$$;

CREATE OR REPLACE FUNCTION forge_readable_projects(viewer text) RETURNS SETOF project_access
LANGUAGE SQL STABLE AS $$
    SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,viewer,coalesce(a.role,'reader'),
           coalesce(p.display_name,p.name),p.description,p.require_resolved_discussions,
           p.namespace_id,a.direct_level,a.group_level,p.squash_option,p.merge_method,p.visibility
    FROM projects p LEFT JOIN project_access a ON a.id=p.id AND a.actor=viewer
    WHERE p.ready AND (p.visibility='public' OR a.id IS NOT NULL
        OR (p.visibility='internal' AND forge_can_read_internal(viewer)))
$$;
