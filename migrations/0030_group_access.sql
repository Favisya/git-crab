CREATE TABLE group_members (
    namespace_id bigint NOT NULL REFERENCES namespaces(id) ON DELETE CASCADE,
    username text NOT NULL REFERENCES accounts(username),
    access_level integer NOT NULL CHECK(access_level IN (20,30,50)),
    PRIMARY KEY(namespace_id,username)
);
CREATE INDEX group_members_by_account ON group_members(username,namespace_id);
CREATE VIEW namespace_access AS
SELECT n.id AS namespace_id,n.personal_owner AS actor,50 AS access_level
FROM namespaces n WHERE n.personal_owner IS NOT NULL
UNION ALL
SELECT n.id,g.username,max(g.access_level) FROM namespaces n
JOIN group_members g ON g.namespace_id=ANY(n.traversal_ids) WHERE n.kind='group' GROUP BY n.id,g.username;
CREATE VIEW project_grants AS
SELECT p.id,p.owner AS actor,50 AS direct_level,NULL::integer AS group_level FROM projects p
JOIN namespaces n ON p.namespace_id=n.id WHERE n.kind='user' AND p.ready
UNION ALL
SELECT p.id,m.username,CASE m.role WHEN 'writer' THEN 30 ELSE 20 END,NULL
FROM projects p JOIN members m ON m.project_id=p.id WHERE p.ready
UNION ALL
SELECT p.id,a.actor,NULL,a.access_level FROM projects p
JOIN namespaces n ON n.id=p.namespace_id AND n.kind='group'
JOIN namespace_access a ON a.namespace_id=n.id WHERE p.ready;
CREATE OR REPLACE VIEW project_access AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level) WHEN 50 THEN 'owner' WHEN 30 THEN 'writer' ELSE 'reader' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;

-- An assignee may be a member through several ancestors and direct grants.
-- Serialize assignment and membership changes for that account, and clear
-- assignments only when the last effective grant goes away.
ALTER TABLE issue_assignees DROP CONSTRAINT issue_assignees_project_id_member_name_fkey;
ALTER TABLE issue_assignees DROP CONSTRAINT issue_assignees_project_id_owner_name_fkey;
ALTER TABLE review_assignees DROP CONSTRAINT review_assignees_project_id_member_name_fkey;
ALTER TABLE review_assignees DROP CONSTRAINT review_assignees_project_id_owner_name_fkey;
ALTER TABLE issue_assignees ADD FOREIGN KEY(member_name) REFERENCES accounts(username), ADD FOREIGN KEY(owner_name) REFERENCES accounts(username);
ALTER TABLE review_assignees ADD FOREIGN KEY(member_name) REFERENCES accounts(username), ADD FOREIGN KEY(owner_name) REFERENCES accounts(username);
CREATE FUNCTION forge_check_assignee() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE who text := coalesce(NEW.member_name,NEW.owner_name);
BEGIN
    PERFORM 1 FROM accounts WHERE username=who FOR NO KEY UPDATE;
    IF NOT EXISTS(SELECT FROM project_access WHERE id=NEW.project_id AND actor=who) THEN
        RAISE EXCEPTION 'assignee lost access' USING ERRCODE='foreign_key_violation';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER check_issue_assignee BEFORE INSERT OR UPDATE ON issue_assignees FOR EACH ROW EXECUTE FUNCTION forge_check_assignee();
CREATE TRIGGER check_review_assignee BEFORE INSERT OR UPDATE ON review_assignees FOR EACH ROW EXECUTE FUNCTION forge_check_assignee();
CREATE FUNCTION forge_lock_grant() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        PERFORM 1 FROM accounts WHERE username=OLD.username FOR NO KEY UPDATE;
        RETURN OLD;
    END IF;
    PERFORM 1 FROM accounts WHERE username=NEW.username FOR NO KEY UPDATE;
    RETURN NEW;
END $$;
CREATE TRIGGER lock_project_grant BEFORE INSERT OR UPDATE OR DELETE ON members FOR EACH ROW EXECUTE FUNCTION forge_lock_grant();
CREATE TRIGGER lock_group_grant BEFORE INSERT OR UPDATE OR DELETE ON group_members FOR EACH ROW EXECUTE FUNCTION forge_lock_grant();
CREATE FUNCTION forge_cleanup_assignments() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM issue_assignees x WHERE coalesce(x.member_name,x.owner_name)=OLD.username
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=OLD.username);
    DELETE FROM review_assignees x WHERE coalesce(x.member_name,x.owner_name)=OLD.username
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=OLD.username);
    RETURN OLD;
END $$;
CREATE TRIGGER cleanup_project_grant AFTER DELETE ON members FOR EACH ROW EXECUTE FUNCTION forge_cleanup_assignments();
CREATE TRIGGER cleanup_group_grant AFTER DELETE ON group_members FOR EACH ROW EXECUTE FUNCTION forge_cleanup_assignments();
