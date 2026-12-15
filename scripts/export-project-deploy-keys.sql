\set ON_ERROR_STOP on
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY;

SELECT json_build_object(
    'project_id', g.project_id,
    'id', k.id,
    'user_id', k.user_id,
    'title', k.title,
    'key', k.key,
    'fingerprint_sha256', encode(k.fingerprint_sha256, 'base64'),
    'created_at', k.created_at AT TIME ZONE 'UTC',
    'last_used_at', k.last_used_at AT TIME ZONE 'UTC',
    'expires_at', k.expires_at,
    'can_push', g.can_push
)
FROM deploy_keys_projects g
JOIN keys k ON k.id = g.deploy_key_id
WHERE g.project_id = :'project_id'::bigint AND k.type = 'DeployKey'
ORDER BY k.id;

COMMIT;
