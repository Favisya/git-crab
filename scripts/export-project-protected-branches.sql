\set ON_ERROR_STOP on
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY;

SELECT json_build_object(
    'project_id', b.project_id,
    'id', b.id,
    'name', b.name,
    'created_at', b.created_at AT TIME ZONE 'UTC',
    'updated_at', b.updated_at AT TIME ZONE 'UTC',
    'code_owner_approval_required', b.code_owner_approval_required,
    'allow_force_push', b.allow_force_push,
    'push_access_levels', coalesce(entries.push, '[]'::jsonb),
    'merge_access_levels', coalesce(entries.merge, '[]'::jsonb),
    'unprotect_access_levels', coalesce(entries.unprotect, '[]'::jsonb)
)
FROM protected_branches b
CROSS JOIN LATERAL (
    SELECT jsonb_agg(entry.body ORDER BY entry.id) FILTER (WHERE entry.kind = 'push') AS push,
           jsonb_agg(entry.body ORDER BY entry.id) FILTER (WHERE entry.kind = 'merge') AS merge,
           jsonb_agg(entry.body ORDER BY entry.id) FILTER (WHERE entry.kind = 'unprotect') AS unprotect
    FROM (
        SELECT level.kind, level.id,
               jsonb_build_object(
                   'id', level.id,
                   'protected_branch_id', level.protected_branch_id,
                   'access_level', level.access_level,
                   'user_id', level.user_id,
                   'group_id', level.group_id,
                   'deploy_key_id', level.deploy_key_id
               )
               -- Preserve exceptions and inconsistent scopes so a strict importer can reject them.
               || jsonb_strip_nulls(jsonb_build_object(
                   'member_role_id', level.member_role_id,
                   'protected_branch_project_id', nullif(level.protected_branch_project_id, b.project_id),
                   'protected_branch_namespace_id', level.protected_branch_namespace_id
               )) AS body
        FROM (
            SELECT 'push' AS kind, p.id, p.protected_branch_id, p.access_level,
                   p.user_id, p.group_id, p.deploy_key_id, p.member_role_id,
                   p.protected_branch_project_id, p.protected_branch_namespace_id
            FROM protected_branch_push_access_levels p
            WHERE p.protected_branch_id = b.id
            UNION ALL
            SELECT 'merge', m.id, m.protected_branch_id, m.access_level,
                   m.user_id, m.group_id, NULL::bigint, m.member_role_id,
                   m.protected_branch_project_id, m.protected_branch_namespace_id
            FROM protected_branch_merge_access_levels m
            WHERE m.protected_branch_id = b.id
            UNION ALL
            SELECT 'unprotect', u.id, u.protected_branch_id, u.access_level,
                   u.user_id, u.group_id, NULL::bigint, u.member_role_id,
                   u.protected_branch_project_id, u.protected_branch_namespace_id
            FROM protected_branch_unprotect_access_levels u
            WHERE u.protected_branch_id = b.id
        ) level
    ) entry
) entries
WHERE b.project_id = :'project_id'::bigint
ORDER BY b.name, b.id;

COMMIT;
