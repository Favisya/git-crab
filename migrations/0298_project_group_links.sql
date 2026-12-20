CREATE TABLE project_group_links (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    group_id bigint NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    group_access integer NOT NULL CHECK (group_access IN (10,15,20,30,40,50)),
    expires_at date,
    UNIQUE (project_id,group_id)
);
CREATE INDEX project_group_links_group ON project_group_links(group_id,project_id);
CREATE INDEX project_group_links_expiry ON project_group_links(expires_at,id)
    WHERE expires_at IS NOT NULL;

-- A share confers access to this project only. Resolve membership at read time
-- so expiry, demotion and revocation also apply to Git and existing sessions.
CREATE OR REPLACE VIEW project_grants AS
SELECT p.id,p.owner AS actor,50 AS direct_level,NULL::integer AS group_level
FROM projects p JOIN namespaces n ON n.id=p.namespace_id WHERE n.kind='user' AND p.ready
UNION ALL
SELECT p.id,m.username,forge_project_member_level(m.role),NULL
FROM projects p JOIN members m ON m.project_id=p.id
WHERE p.ready AND forge_membership_active(m.expires_at)
UNION ALL
SELECT p.id,a.actor,NULL,a.access_level FROM projects p
JOIN namespaces n ON n.id=p.namespace_id AND n.kind='group'
JOIN namespace_membership a ON a.namespace_id=n.id WHERE p.ready
UNION ALL
SELECT p.id,m.actor,NULL,least(l.group_access,m.access_level)
FROM project_group_links l JOIN projects p ON p.id=l.project_id
JOIN namespace_membership m ON m.namespace_id=l.group_id
WHERE p.ready AND forge_membership_active(l.expires_at)
  AND NOT forge_group_pending_deletion(l.group_id);

-- Cap each underlying membership separately. Two memberships with different
-- levels can tie at the link's cap and remain valid for different durations.
CREATE OR REPLACE FUNCTION forge_project_member_expiry(pid uuid, who text, inherited boolean) RETURNS date
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    WITH scope AS (
        SELECT n.id,n.kind,n.personal_owner FROM projects p
        JOIN namespaces n ON n.id=p.namespace_id WHERE p.id=pid AND p.ready
    ), terms(level,until_date) AS (
        SELECT 50,NULL::date FROM scope WHERE personal_owner=who
        UNION ALL
        SELECT forge_project_member_level(m.role),m.expires_at
        FROM members m WHERE m.project_id=pid AND m.username=who AND forge_membership_active(m.expires_at)
        UNION ALL
        SELECT g.level,g.until_date FROM scope n
        CROSS JOIN LATERAL forge_group_member_term(n.id,who) g
        WHERE inherited AND n.kind='group'
        UNION ALL
        SELECT least(m.access_level,l.group_access),least(m.expires_at,l.expires_at)
        FROM project_group_links l JOIN namespaces n ON n.id=l.group_id
        JOIN group_members m ON m.namespace_id=ANY(n.traversal_ids)
        WHERE inherited AND l.project_id=pid AND m.username=who
          AND forge_membership_active(m.expires_at) AND forge_membership_active(l.expires_at)
          AND NOT forge_group_pending_deletion(l.group_id)
    )
    SELECT until_date FROM terms ORDER BY level DESC,until_date DESC NULLS FIRST LIMIT 1
$$;

-- Keep assignees that have another grant. A deleted share must never make
-- obsolete assignments reappear after a later invitation to the same group.
CREATE FUNCTION forge_unshare_project() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM forge_prune_assignments(a.actor)
    FROM (
        SELECT coalesce(member_name,owner_name) AS actor FROM issue_assignees WHERE project_id=OLD.project_id
        UNION
        SELECT coalesce(member_name,owner_name) FROM review_assignees WHERE project_id=OLD.project_id
        UNION
        SELECT username FROM review_reviewers WHERE project_id=OLD.project_id
    ) a;
    RETURN OLD;
END $$;
CREATE TRIGGER unshare_project AFTER DELETE ON project_group_links
    FOR EACH ROW EXECUTE FUNCTION forge_unshare_project();
