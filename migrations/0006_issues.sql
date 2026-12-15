ALTER TABLE accounts ADD COLUMN api_id bigint GENERATED ALWAYS AS IDENTITY UNIQUE;
CREATE TABLE issue_counters (
    project_id uuid PRIMARY KEY REFERENCES projects(id),
    last_iid bigint NOT NULL CHECK (last_iid > 0)
);
CREATE TABLE issues (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id),
    iid bigint NOT NULL,
    title text NOT NULL,
    description text NOT NULL DEFAULT '',
    author text NOT NULL REFERENCES accounts(username),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    closed_at timestamptz,
    closed_by text REFERENCES accounts(username),
    UNIQUE(project_id,iid),
    CHECK ((closed_at IS NULL) = (closed_by IS NULL))
);
CREATE TABLE issue_notes (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint NOT NULL REFERENCES issues(id),
    author text NOT NULL REFERENCES accounts(username),
    body text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX issue_notes_by_issue ON issue_notes(issue_id,id);
CREATE INDEX issues_by_updated ON issues(project_id,updated_at,iid);
CREATE VIEW issue_details AS
SELECT i.*, a.api_id AS author_id, c.api_id AS closer_id,
       (SELECT count(*) FROM issue_notes n WHERE n.issue_id=i.id) AS note_count
FROM issues i JOIN accounts a ON i.author=a.username
LEFT JOIN accounts c ON c.username=i.closed_by;
CREATE VIEW issue_note_details AS
SELECT n.*, a.api_id AS author_id FROM issue_notes n JOIN accounts a ON a.username=n.author;
