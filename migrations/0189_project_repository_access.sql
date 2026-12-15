-- Existing projects retain their previous repository policy until configured.
ALTER TABLE projects ADD COLUMN repository_access_level text
    CHECK (repository_access_level IN ('enabled','private','disabled'));
ALTER TABLE projects ALTER COLUMN repository_access_level SET DEFAULT 'enabled';

CREATE FUNCTION forge_repository_code_enabled(project uuid) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT EXISTS (
        SELECT FROM projects p WHERE p.id=$1 AND p.ready
            AND p.repository_access_level IS DISTINCT FROM 'disabled'
    )
$$;

CREATE FUNCTION forge_repository_code_readable(project uuid, viewer text) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT EXISTS (
        SELECT FROM projects p WHERE p.id=$1 AND p.ready
            AND p.repository_access_level IS DISTINCT FROM 'disabled'
            AND (p.visibility='public'
                OR (p.visibility='internal' AND forge_can_read_internal($2))
                OR EXISTS (SELECT FROM project_access a WHERE a.id=p.id AND a.actor=$2))
            AND (p.repository_access_level IS DISTINCT FROM 'private'
                OR EXISTS (SELECT FROM project_grants g WHERE g.id=p.id AND g.actor=$2))
    )
$$;
