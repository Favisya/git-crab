-- NULL keeps the previous access behavior until an existing project is configured.
ALTER TABLE projects ADD COLUMN merge_requests_access_level text
    CHECK (merge_requests_access_level IN ('enabled','private','disabled'));

CREATE FUNCTION forge_merge_requests_available(project uuid, viewer text) RETURNS boolean
LANGUAGE SQL STABLE AS $$
    SELECT CASE p.merge_requests_access_level
        WHEN 'disabled' THEN false
        WHEN 'private' THEN EXISTS (
            SELECT FROM project_access a WHERE a.id=p.id AND a.actor=$2
                AND greatest(a.direct_level,a.group_level)>=20
        )
        ELSE true
    END FROM projects p WHERE p.id=$1
$$;
