ALTER TABLE members ADD COLUMN expires_at date;
ALTER TABLE group_members ADD COLUMN expires_at date;

-- Use the UTC date of the permission check, including statements in a transaction
-- opened before midnight. A NULL expiry represents membership without an end date.
CREATE FUNCTION forge_membership_active(expiry date) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT expiry IS NULL OR expiry > (statement_timestamp() AT TIME ZONE 'UTC')::date
$$;

CREATE OR REPLACE VIEW namespace_access AS
SELECT n.id AS namespace_id, n.personal_owner AS actor, 50 AS access_level
FROM namespaces n WHERE n.personal_owner IS NOT NULL
UNION ALL
SELECT n.id, g.username, max(g.access_level)
FROM namespaces n JOIN group_members g ON g.namespace_id=ANY(n.traversal_ids)
WHERE n.kind='group' AND forge_membership_active(g.expires_at)
GROUP BY n.id,g.username;

CREATE OR REPLACE VIEW project_grants AS
SELECT p.id,p.owner AS actor,50 AS direct_level,NULL::integer AS group_level
FROM projects p JOIN namespaces n ON p.namespace_id=n.id WHERE n.kind='user' AND p.ready
UNION ALL
SELECT p.id,m.username,CASE m.role WHEN 'maintainer' THEN 40 WHEN 'writer' THEN 30 ELSE 20 END,NULL
FROM projects p JOIN members m ON m.project_id=p.id
WHERE p.ready AND forge_membership_active(m.expires_at)
UNION ALL
SELECT p.id,a.actor,NULL,a.access_level FROM projects p
JOIN namespaces n ON n.id=p.namespace_id AND n.kind='group'
JOIN namespace_access a ON a.namespace_id=n.id WHERE p.ready;

-- A reader of a membership list needs the end date of the effective role.
-- Equal roles last until the latest grant ends, and a permanent grant wins a tie.
CREATE FUNCTION forge_group_member_term(scope_id bigint, who text)
RETURNS TABLE (level integer, until_date date)
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT g.access_level,g.expires_at
    FROM namespaces n JOIN group_members g ON g.namespace_id=ANY(n.traversal_ids)
    WHERE n.id=scope_id AND g.username=who AND forge_membership_active(g.expires_at)
    ORDER BY g.access_level DESC,g.expires_at DESC NULLS FIRST
    LIMIT 1
$$;

CREATE FUNCTION forge_project_member_expiry(pid uuid, who text, inherited boolean) RETURNS date
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    WITH scope AS (
        SELECT n.id,n.kind,n.personal_owner FROM projects p
        JOIN namespaces n ON n.id=p.namespace_id WHERE p.id=pid AND p.ready
    ), terms(level,until_date) AS (
        SELECT 50,NULL::date FROM scope WHERE personal_owner=who
        UNION ALL
        SELECT CASE m.role WHEN 'maintainer' THEN 40 WHEN 'writer' THEN 30 ELSE 20 END,m.expires_at
        FROM members m WHERE m.project_id=pid AND m.username=who AND forge_membership_active(m.expires_at)
        UNION ALL
        SELECT g.level,g.until_date FROM scope n
        CROSS JOIN LATERAL forge_group_member_term(n.id,who) g
        WHERE inherited AND n.kind='group'
    )
    SELECT until_date FROM terms ORDER BY level DESC,until_date DESC NULLS FIRST LIMIT 1
$$;
