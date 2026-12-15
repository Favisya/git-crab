CREATE TABLE review_labels (
    project_id uuid NOT NULL,
    review_iid bigint NOT NULL,
    label_id bigint NOT NULL,
    PRIMARY KEY(project_id,review_iid,label_id),
    FOREIGN KEY(project_id,review_iid) REFERENCES reviews(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,label_id) REFERENCES project_labels(project_id,id) ON DELETE CASCADE
);
CREATE INDEX review_labels_by_label ON review_labels(project_id,label_id,review_iid);

CREATE TABLE review_assignees (
    project_id uuid NOT NULL,
    review_iid bigint NOT NULL,
    member_name text,
    owner_name text,
    CHECK (num_nonnulls(member_name,owner_name)=1),
    PRIMARY KEY(project_id,review_iid),
    FOREIGN KEY(project_id,review_iid) REFERENCES reviews(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,member_name) REFERENCES members(project_id,username) ON DELETE CASCADE,
    FOREIGN KEY(project_id,owner_name) REFERENCES projects(id,owner) ON DELETE CASCADE
);
CREATE INDEX review_assignees_by_member ON review_assignees(project_id,member_name);

CREATE VIEW review_details AS
SELECT r.*,a.api_id AS author_id,m.title AS milestone_title,m.data AS milestone,
    member.api_id AS assignee_id,member.username AS assignee_name,
    ARRAY(SELECT l.name FROM review_labels x JOIN project_labels l ON l.id=x.label_id
          WHERE x.project_id=r.project_id AND x.review_iid=r.iid ORDER BY l.name COLLATE "C") AS labels
FROM reviews r JOIN accounts a ON a.username=r.author
LEFT JOIN milestone_details m ON m.id=r.milestone_id
LEFT JOIN review_assignees x ON x.project_id=r.project_id AND x.review_iid=r.iid
LEFT JOIN accounts member ON member.username=coalesce(x.member_name,x.owner_name);
