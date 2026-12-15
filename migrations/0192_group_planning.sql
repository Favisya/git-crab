ALTER TABLE project_labels ALTER COLUMN project_id DROP NOT NULL,
    ADD COLUMN group_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    ADD CHECK (num_nonnulls(project_id,group_id)=1),
    ADD UNIQUE (group_id,name);

ALTER TABLE project_milestones ALTER COLUMN project_id DROP NOT NULL,
    ADD COLUMN group_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    ADD CHECK (num_nonnulls(project_id,group_id)=1),
    ADD UNIQUE (group_id,iid), ADD UNIQUE (group_id,title);

CREATE TABLE group_milestone_counters (
    group_id bigint PRIMARY KEY REFERENCES namespaces(id) ON DELETE CASCADE,
    last_iid bigint NOT NULL CHECK (last_iid > 0)
);

ALTER TABLE project_boards ALTER COLUMN project_id DROP NOT NULL,
    ADD COLUMN group_id bigint REFERENCES namespaces(id) ON DELETE CASCADE,
    ADD CHECK (num_nonnulls(project_id,group_id)=1),
    ADD UNIQUE (group_id,id);

ALTER TABLE project_board_lists ALTER COLUMN project_id DROP NOT NULL,
    ALTER COLUMN label_id DROP NOT NULL,
    ALTER COLUMN position DROP NOT NULL,
    ADD COLUMN kind text NOT NULL DEFAULT 'label' CHECK (kind IN ('label','backlog','closed')),
    ADD CHECK ((kind='label') = (label_id IS NOT NULL AND position IS NOT NULL)),
    ADD COLUMN group_id bigint,
    ADD CHECK (num_nonnulls(project_id,group_id)=1),
    ADD FOREIGN KEY (group_id,board_id) REFERENCES project_boards(group_id,id) ON DELETE CASCADE,
    DROP CONSTRAINT project_board_lists_project_id_label_id_fkey,
    ADD FOREIGN KEY (label_id) REFERENCES project_labels(id) ON DELETE CASCADE;

CREATE UNIQUE INDEX project_board_system_lists ON project_board_lists(board_id,kind) WHERE kind<>'label';
INSERT INTO project_board_lists(project_id,group_id,board_id,kind)
    SELECT project_id,group_id,id,kind FROM project_boards CROSS JOIN (VALUES('backlog'),('closed')) AS kinds(kind);

CREATE TABLE board_issue_positions (
    board_id bigint NOT NULL REFERENCES project_boards(id) ON DELETE CASCADE,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    position bigint NOT NULL,
    PRIMARY KEY (board_id,issue_id)
);

CREATE FUNCTION forge_project_in_group(project uuid, owner_group bigint) RETURNS boolean
LANGUAGE SQL STABLE PARALLEL SAFE AS $$
    SELECT EXISTS (SELECT FROM projects p JOIN namespaces n ON n.id=p.namespace_id
                   WHERE p.id=project AND n.traversal_ids @> ARRAY[owner_group])
$$;

CREATE FUNCTION forge_planning_scope(pid uuid, project uuid, owner_group bigint) RETURNS boolean
LANGUAGE SQL STABLE PARALLEL SAFE AS $$
    SELECT coalesce(pid=project,forge_project_in_group(pid,owner_group))
$$;

ALTER TABLE issue_labels DROP CONSTRAINT issue_labels_project_id_label_id_fkey,
    ADD FOREIGN KEY (label_id) REFERENCES project_labels(id) ON DELETE CASCADE;
ALTER TABLE review_labels DROP CONSTRAINT review_labels_project_id_label_id_fkey,
    ADD FOREIGN KEY (label_id) REFERENCES project_labels(id) ON DELETE CASCADE;

CREATE FUNCTION forge_check_planning_label() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE allowed boolean;
BEGIN
    IF NEW.label_id IS NULL THEN
        RETURN NEW;
    END IF;
    IF TG_TABLE_NAME='project_board_lists' AND NEW.project_id IS NULL THEN
        SELECT EXISTS (
            SELECT FROM project_labels l JOIN namespaces g ON g.id=NEW.group_id
            WHERE l.id=NEW.label_id AND g.traversal_ids @> ARRAY[l.group_id]
        ) INTO allowed;
    ELSE
        SELECT EXISTS (SELECT FROM project_labels l WHERE l.id=NEW.label_id
            AND forge_planning_scope(NEW.project_id,l.project_id,l.group_id)) INTO allowed;
    END IF;
    IF NOT allowed THEN
        RAISE EXCEPTION 'Label is outside the planning scope' USING ERRCODE='23503';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER check_issue_label_scope BEFORE INSERT OR UPDATE OF label_id,project_id ON issue_labels
    FOR EACH ROW EXECUTE FUNCTION forge_check_planning_label();
CREATE TRIGGER check_review_label_scope BEFORE INSERT OR UPDATE OF label_id,project_id ON review_labels
    FOR EACH ROW EXECUTE FUNCTION forge_check_planning_label();
CREATE TRIGGER check_board_label_scope BEFORE INSERT OR UPDATE OF label_id,project_id,group_id ON project_board_lists
    FOR EACH ROW EXECUTE FUNCTION forge_check_planning_label();

ALTER TABLE issues DROP CONSTRAINT issues_project_id_milestone_id_fkey,
    ADD FOREIGN KEY (milestone_id) REFERENCES project_milestones(id) ON DELETE SET NULL;
ALTER TABLE reviews DROP CONSTRAINT reviews_project_id_milestone_id_fkey,
    ADD FOREIGN KEY (milestone_id) REFERENCES project_milestones(id) ON DELETE SET NULL;

CREATE FUNCTION forge_check_planning_milestone() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.milestone_id IS NOT NULL AND NOT EXISTS (
        SELECT FROM project_milestones m WHERE m.id=NEW.milestone_id
            AND forge_planning_scope(NEW.project_id,m.project_id,m.group_id)
    ) THEN
        RAISE EXCEPTION 'Milestone is outside the planning scope' USING ERRCODE='23503';
    END IF;
    RETURN NEW;
END $$;

CREATE TRIGGER check_issue_milestone_scope BEFORE INSERT OR UPDATE OF milestone_id,project_id ON issues
    FOR EACH ROW EXECUTE FUNCTION forge_check_planning_milestone();
CREATE TRIGGER check_review_milestone_scope BEFORE INSERT OR UPDATE OF milestone_id,project_id ON reviews
    FOR EACH ROW EXECUTE FUNCTION forge_check_planning_milestone();

CREATE OR REPLACE VIEW milestone_details AS
SELECT m.id,m.project_id,m.iid,m.title,m.description,m.state,m.start_date,m.due_date,m.created_at,m.updated_at,
    (to_jsonb(m) - 'project_id' - 'group_id')
    || CASE WHEN m.group_id IS NULL THEN jsonb_build_object('project_id',p.api_id)
            ELSE jsonb_build_object('group_id',m.group_id,'group_path',g.full_path) END
    || jsonb_build_object('expired',coalesce(m.due_date < (now() AT TIME ZONE 'UTC')::date,false)) AS data,
    m.group_id
FROM project_milestones m LEFT JOIN projects p ON p.id=m.project_id
LEFT JOIN namespaces g ON g.id=m.group_id;

CREATE OR REPLACE VIEW labeled_issues AS
SELECT i.*,ARRAY(SELECT l.name FROM issue_labels x JOIN project_labels l ON l.id=x.label_id
    WHERE x.project_id=i.project_id AND x.issue_iid=i.iid
      AND forge_planning_scope(i.project_id,l.project_id,l.group_id) ORDER BY l.name COLLATE "C") AS labels
FROM issue_core i;

CREATE OR REPLACE VIEW issue_details AS
SELECT a.*,m.id AS milestone_id,m.title AS milestone_title,m.data AS milestone,
    i.is_closed,i.due_date,i.confidential,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsup') AS upvotes,
    (SELECT count(*) FROM issue_awards w WHERE w.issue_id=i.id AND w.name='thumbsdown') AS downvotes,
    i.issue_type
FROM assigned_issues a JOIN issues i ON i.id=a.id LEFT JOIN milestone_details m ON m.id=i.milestone_id
    AND forge_planning_scope(i.project_id,m.project_id,m.group_id);

CREATE OR REPLACE VIEW review_details AS
SELECT r.id,r.project_id,r.author,r.title,r.source_branch,r.target_branch,r.created_at,
    r.api_id,r.iid,r.description,m.id AS milestone_id,a.api_id AS author_id,m.title AS milestone_title,m.data AS milestone,
    member.api_id AS assignee_id,member.username AS assignee_name,
    ARRAY(SELECT l.name FROM review_labels x JOIN project_labels l ON l.id=x.label_id
          WHERE x.project_id=r.project_id AND x.review_iid=r.iid
            AND forge_planning_scope(r.project_id,l.project_id,l.group_id) ORDER BY l.name COLLATE "C") AS labels,
    r.remove_source_branch,r.squash
FROM reviews r JOIN accounts a ON a.username=r.author
LEFT JOIN milestone_details m ON m.id=r.milestone_id AND forge_planning_scope(r.project_id,m.project_id,m.group_id)
LEFT JOIN review_assignees x ON x.project_id=r.project_id AND x.review_iid=r.iid
LEFT JOIN accounts member ON member.username=coalesce(x.member_name,x.owner_name)
    AND EXISTS(SELECT FROM project_access a WHERE a.id=x.project_id AND a.actor=member.username);

ALTER TABLE members DROP CONSTRAINT members_role_check,
    ADD CONSTRAINT members_role_check CHECK (role IN ('guest','planner','reader','writer','maintainer'));
ALTER TABLE group_members DROP CONSTRAINT group_members_access_level_check,
    ADD CONSTRAINT group_members_access_level_check CHECK (access_level IN (10,15,20,30,40,50));

CREATE OR REPLACE FUNCTION forge_project_member_level(role text) RETURNS integer
LANGUAGE SQL IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE role WHEN 'guest' THEN 10 WHEN 'planner' THEN 15 WHEN 'reader' THEN 20
        WHEN 'writer' THEN 30 WHEN 'maintainer' THEN 40 END
$$;

CREATE OR REPLACE VIEW project_membership AS
SELECT p.id,p.api_id,p.name,p.owner,p.default_branch,g.actor,
       CASE greatest(g.direct_level,g.group_level)
           WHEN 50 THEN 'owner' WHEN 40 THEN 'maintainer' WHEN 30 THEN 'writer'
           WHEN 20 THEN 'reader' WHEN 15 THEN 'planner' WHEN 10 THEN 'guest' END AS role,
       coalesce(p.display_name,p.name) AS display_name,p.description,p.require_resolved_discussions,
       p.namespace_id,g.direct_level,g.group_level,p.squash_option,p.merge_method,p.visibility
FROM projects p JOIN (SELECT id,actor,max(direct_level) AS direct_level,max(group_level) AS group_level
    FROM project_grants GROUP BY id,actor) g ON g.id=p.id;

CREATE OR REPLACE FUNCTION forge_readable_issues(viewer text, pid uuid) RETURNS SETOF issue_details
LANGUAGE SQL STABLE AS $$
    SELECT i.id,i.project_id,i.iid,i.title,i.description,i.author,i.created_at,i.updated_at,i.closed_at,i.closed_by,
           i.author_id,i.closer_id,i.note_count+CASE WHEN forge_can_read_internal_issue_notes(viewer,pid)
               THEN (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id AND n.internal) ELSE 0 END,
           i.labels,i.assignee_name,i.assignee_id,i.milestone_id,i.milestone_title,i.milestone,
           i.is_closed,i.due_date,i.confidential,i.upvotes,i.downvotes,i.issue_type
    FROM issue_details i JOIN forge_visible_projects(viewer) p ON p.id=i.project_id
    WHERE i.project_id=pid AND (NOT i.confidential OR i.author=viewer OR i.assignee_name=viewer
        OR greatest(p.direct_level,p.group_level)>=15)
$$;
