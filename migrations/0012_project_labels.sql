CREATE TABLE project_labels (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    name text NOT NULL,
    color text NOT NULL DEFAULT '#6699cc' CHECK (color ~ '^#[0-9a-fA-F]{6}$'),
    description text NOT NULL DEFAULT '',
    archived boolean NOT NULL DEFAULT false,
    priority integer,
    UNIQUE(project_id,name),
    UNIQUE(project_id,id)
);
CREATE TABLE issue_labels (
    project_id uuid NOT NULL,
    issue_iid bigint NOT NULL,
    label_id bigint NOT NULL,
    PRIMARY KEY(project_id,issue_iid,label_id),
    FOREIGN KEY(project_id,issue_iid) REFERENCES issues(project_id,iid) ON DELETE CASCADE,
    FOREIGN KEY(project_id,label_id) REFERENCES project_labels(project_id,id) ON DELETE CASCADE
);
CREATE INDEX issue_labels_by_label ON issue_labels(project_id,label_id,issue_iid);
ALTER VIEW issue_details RENAME TO issue_core;
CREATE VIEW issue_details AS
SELECT i.*,ARRAY(SELECT l.name FROM issue_labels x JOIN project_labels l ON l.id=x.label_id
    WHERE x.project_id=i.project_id AND x.issue_iid=i.iid ORDER BY l.name COLLATE "C") AS labels
FROM issue_core i;
