-- A NULL project follows its immediate namespace. CE subgroups have their
-- own default, independent of their parent's LFS preference.
ALTER TABLE namespaces ADD COLUMN lfs_enabled boolean NOT NULL DEFAULT true;
ALTER TABLE projects ADD COLUMN lfs_enabled boolean;
ALTER TABLE gitlab_project_policy_imports ADD COLUMN lfs_enabled boolean;

CREATE FUNCTION forge_lfs_enabled(project uuid) RETURNS boolean
LANGUAGE sql STABLE STRICT AS $$
    SELECT coalesce(p.lfs_enabled, n.lfs_enabled)
    FROM projects p JOIN namespaces n ON n.id = p.namespace_id
    WHERE p.id = $1
$$;
