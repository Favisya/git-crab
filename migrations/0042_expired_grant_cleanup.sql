CREATE INDEX members_by_actor_with_expiry ON members(username,expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX members_by_expiry ON members(expires_at,project_id,username) WHERE expires_at IS NOT NULL;
CREATE INDEX group_members_by_expiry ON group_members(expires_at,namespace_id,username) WHERE expires_at IS NOT NULL;
CREATE INDEX issue_assignees_by_actor ON issue_assignees((coalesce(member_name,owner_name)),project_id);
CREATE INDEX review_assignees_by_actor ON review_assignees((coalesce(member_name,owner_name)),project_id);

CREATE FUNCTION forge_prune_assignments(who text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM issue_assignees x WHERE coalesce(x.member_name,x.owner_name)=who
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=who);
    DELETE FROM review_assignees x WHERE coalesce(x.member_name,x.owner_name)=who
        AND NOT EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=who);
END $$;

CREATE OR REPLACE FUNCTION forge_cleanup_assignments() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM forge_prune_assignments(OLD.username);
    RETURN NULL;
END $$;

CREATE TRIGGER expire_project_assignments AFTER UPDATE OF expires_at ON members
    FOR EACH ROW WHEN (NEW.expires_at IS DISTINCT FROM OLD.expires_at AND NOT forge_membership_active(NEW.expires_at))
    EXECUTE FUNCTION forge_cleanup_assignments();
CREATE TRIGGER expire_group_assignments AFTER UPDATE OF expires_at ON group_members
    FOR EACH ROW WHEN (NEW.expires_at IS DISTINCT FROM OLD.expires_at AND NOT forge_membership_active(NEW.expires_at))
    EXECUTE FUNCTION forge_cleanup_assignments();

-- If a grant expires during the night and is renewed before cleanup runs, do
-- the missed cleanup under the account lock, while the old ACL is still visible.
CREATE OR REPLACE FUNCTION forge_lock_grant() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' THEN
        PERFORM 1 FROM accounts WHERE username=OLD.username FOR NO KEY UPDATE;
        RETURN OLD;
    END IF;
    PERFORM 1 FROM accounts WHERE username=NEW.username FOR NO KEY UPDATE;
    IF EXISTS(SELECT FROM members WHERE username=NEW.username AND expires_at <= (statement_timestamp() AT TIME ZONE 'UTC')::date)
        OR EXISTS(SELECT FROM group_members WHERE username=NEW.username AND expires_at <= (statement_timestamp() AT TIME ZONE 'UTC')::date) THEN
        PERFORM forge_prune_assignments(NEW.username);
    END IF;
    RETURN NEW;
END $$;

CREATE OR REPLACE VIEW assigned_issues AS SELECT i.*,a.username AS assignee_name,a.api_id AS assignee_id
FROM labeled_issues i LEFT JOIN issue_assignees x ON x.project_id=i.project_id AND x.issue_iid=i.iid
LEFT JOIN accounts a ON a.username=coalesce(x.member_name,x.owner_name)
    AND EXISTS(SELECT FROM project_access p WHERE p.id=x.project_id AND p.actor=a.username);

CREATE OR REPLACE VIEW review_details AS
SELECT r.id,r.project_id,r.author,r.title,r.source_branch,r.target_branch,r.created_at,
    r.api_id,r.iid,r.description,r.milestone_id,a.api_id AS author_id,m.title AS milestone_title,m.data AS milestone,
    member.api_id AS assignee_id,member.username AS assignee_name,
    ARRAY(SELECT l.name FROM review_labels x JOIN project_labels l ON l.id=x.label_id
          WHERE x.project_id=r.project_id AND x.review_iid=r.iid ORDER BY l.name COLLATE "C") AS labels,
    r.remove_source_branch
FROM reviews r JOIN accounts a ON a.username=r.author
LEFT JOIN milestone_details m ON m.id=r.milestone_id
LEFT JOIN review_assignees x ON x.project_id=r.project_id AND x.review_iid=r.iid
LEFT JOIN accounts member ON member.username=coalesce(x.member_name,x.owner_name)
    AND EXISTS(SELECT FROM project_access p WHERE p.id=x.project_id AND p.actor=member.username);
