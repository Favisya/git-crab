CREATE TABLE project_milestones (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    iid bigint NOT NULL,
    title text NOT NULL, description text NOT NULL DEFAULT '',
    state text NOT NULL DEFAULT 'active' CHECK(state IN ('active','closed')),
    start_date date, due_date date,
    CHECK(start_date IS NULL OR due_date IS NULL OR start_date<=due_date),
    created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE(project_id,iid), UNIQUE(project_id,title), UNIQUE(project_id,id)
);
CREATE TABLE milestone_counters (
    project_id uuid PRIMARY KEY REFERENCES projects(id), last_iid bigint NOT NULL CHECK(last_iid>0)
);
ALTER TABLE issues ADD COLUMN milestone_id bigint,
    ADD FOREIGN KEY(project_id,milestone_id) REFERENCES project_milestones(project_id,id) ON DELETE SET NULL (milestone_id);
ALTER TABLE reviews ADD COLUMN milestone_id bigint,
    ADD FOREIGN KEY(project_id,milestone_id) REFERENCES project_milestones(project_id,id) ON DELETE SET NULL (milestone_id);
CREATE INDEX issues_by_milestone ON issues(project_id,milestone_id,iid);
CREATE INDEX reviews_by_milestone ON reviews(project_id,milestone_id,iid);
CREATE VIEW milestone_details AS
SELECT m.*, (to_jsonb(m) - 'project_id') || jsonb_build_object('project_id',p.api_id,
    'expired',coalesce(m.due_date < (now() AT TIME ZONE 'UTC')::date,false)) AS data
FROM project_milestones m JOIN projects p ON p.id=m.project_id;
ALTER VIEW issue_details RENAME TO assigned_issues;
CREATE VIEW issue_details AS SELECT a.*,i.milestone_id,m.title AS milestone_title,m.data AS milestone
FROM assigned_issues a JOIN issues i ON i.id=a.id LEFT JOIN milestone_details m ON m.id=i.milestone_id;
