\set ON_ERROR_STOP on
\if :{?username}
\else
  \set username ''
\endif
BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY;

SELECT json_build_object(
    'id', k.id,
    'user_id', k.user_id,
    'title', k.title,
    'key', k.key,
    'fingerprint_sha256', encode(k.fingerprint_sha256, 'base64'),
    'usage_type', k.usage_type,
    'type', k.type,
    'created_at', k.created_at AT TIME ZONE 'UTC',
    'expires_at', k.expires_at,
    'last_used_at', k.last_used_at AT TIME ZONE 'UTC',
    'state', u.state,
    'user_type', u.user_type,
    'external', u.external,
    'isolated_organization', EXISTS (
        SELECT 1 FROM organization_isolations oi
        WHERE oi.organization_id = k.organization_id AND oi.isolated
    )
)
FROM keys k
JOIN users u ON u.id = k.user_id
WHERE (:'username' = '' OR u.username = :'username')
ORDER BY k.id;

COMMIT;
