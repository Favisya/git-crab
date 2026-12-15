ALTER TABLE members DROP CONSTRAINT members_role_check,
    ADD CONSTRAINT members_role_check CHECK (role IN ('guest','reader','writer','maintainer'));
ALTER TABLE group_members DROP CONSTRAINT group_members_access_level_check,
    ADD CONSTRAINT group_members_access_level_check CHECK (access_level IN (10,20,30,40,50));

CREATE FUNCTION forge_project_member_level(role text) RETURNS integer
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE role WHEN 'guest' THEN 10 WHEN 'reader' THEN 20
        WHEN 'writer' THEN 30 WHEN 'maintainer' THEN 40 END
$$;

CREATE VIEW namespace_membership AS
SELECT n.id AS namespace_id,n.personal_owner AS actor,50 AS access_level
FROM namespaces n WHERE n.personal_owner IS NOT NULL
UNION ALL
SELECT n.id,g.username,max(g.access_level)
FROM namespaces n JOIN group_members g ON g.namespace_id=ANY(n.traversal_ids)
WHERE n.kind='group' AND forge_membership_active(g.expires_at)
GROUP BY n.id,g.username;

CREATE OR REPLACE VIEW namespace_access AS
SELECT * FROM namespace_membership WHERE access_level>=20;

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
JOIN namespace_membership a ON a.namespace_id=n.id WHERE p.ready;

CREATE VIEW project_membership AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level)
           WHEN 50 THEN 'owner' WHEN 40 THEN 'maintainer' WHEN 30 THEN 'writer'
           WHEN 20 THEN 'reader' WHEN 10 THEN 'guest' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level,p.squash_option,p.merge_method,p.visibility
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;

-- Existing repository readers must never see a private project through a Guest grant.
CREATE OR REPLACE VIEW project_access AS
SELECT * FROM project_membership WHERE greatest(direct_level,group_level)>=20;

CREATE FUNCTION forge_visible_projects(viewer text) RETURNS SETOF project_membership
LANGUAGE SQL STABLE AS $$
    SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,viewer,coalesce(a.role,'reader'),
           coalesce(p.display_name,p.name),p.description,p.require_resolved_discussions,
           p.namespace_id,a.direct_level,a.group_level,p.squash_option,p.merge_method,p.visibility
    FROM projects p LEFT JOIN project_membership a ON a.id=p.id AND a.actor=viewer
    WHERE p.ready AND (p.visibility='public' OR a.id IS NOT NULL
        OR (p.visibility='internal' AND EXISTS(SELECT FROM accounts WHERE username=viewer)))
$$;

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
    )
    SELECT until_date FROM terms ORDER BY level DESC,until_date DESC NULLS FIRST LIMIT 1
$$;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.* FROM issue_details i JOIN forge_visible_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=20)
$$;

CREATE FUNCTION forge_check_issue_assignee() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE who text := coalesce(NEW.member_name,NEW.owner_name);
BEGIN
    PERFORM 1 FROM accounts WHERE username=who FOR NO KEY UPDATE;
    IF NOT EXISTS(SELECT FROM project_membership WHERE id=NEW.project_id AND actor=who) THEN
        RAISE EXCEPTION 'assignee lost access' USING ERRCODE='foreign_key_violation';
    END IF;
    RETURN NEW;
END $$;

DROP TRIGGER check_issue_assignee ON issue_assignees;
CREATE TRIGGER check_issue_assignee BEFORE INSERT OR UPDATE ON issue_assignees
    FOR EACH ROW EXECUTE FUNCTION forge_check_issue_assignee();

CREATE OR REPLACE VIEW assigned_issues AS
SELECT i.*,a.username AS assignee_name,a.api_id AS assignee_id
FROM labeled_issues i LEFT JOIN issue_assignees x ON x.project_id=i.project_id AND x.issue_iid=i.iid
LEFT JOIN accounts a ON a.username=coalesce(x.member_name,x.owner_name)
    AND EXISTS(SELECT FROM project_membership p WHERE p.id=x.project_id AND p.actor=a.username);

CREATE OR REPLACE FUNCTION forge_prune_assignments(who text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM issue_assignees x WHERE coalesce(x.member_name,x.owner_name)=who
        AND NOT EXISTS(SELECT FROM project_membership a WHERE a.id=x.project_id AND a.actor=who);
    DELETE FROM review_assignees x WHERE coalesce(x.member_name,x.owner_name)=who
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=who);
    DELETE FROM review_reviewers x WHERE x.username=who
        AND NOT EXISTS(SELECT FROM forge_readable_projects(who) p WHERE p.id=x.project_id);
END $$;

DROP TRIGGER expire_project_assignments ON members;
CREATE TRIGGER expire_project_assignments AFTER UPDATE OF expires_at,role ON members
    FOR EACH ROW WHEN ((NEW.expires_at IS DISTINCT FROM OLD.expires_at AND NOT forge_membership_active(NEW.expires_at))
        OR (OLD.role<>'guest' AND NEW.role='guest'))
    EXECUTE FUNCTION forge_cleanup_assignments();

DROP TRIGGER expire_group_assignments ON group_members;
CREATE TRIGGER expire_group_assignments AFTER UPDATE OF expires_at,access_level ON group_members
    FOR EACH ROW WHEN ((NEW.expires_at IS DISTINCT FROM OLD.expires_at AND NOT forge_membership_active(NEW.expires_at))
        OR (OLD.access_level>=20 AND NEW.access_level=10))
    EXECUTE FUNCTION forge_cleanup_assignments();
