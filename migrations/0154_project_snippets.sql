ALTER TABLE personal_snippets RENAME TO snippets;
ALTER SEQUENCE personal_snippets_id_seq RENAME TO snippets_id_seq;
ALTER TABLE snippets ADD COLUMN project_id uuid REFERENCES projects(id) ON DELETE CASCADE;
CREATE INDEX snippets_project_id ON snippets(project_id, id) WHERE project_id IS NOT NULL;
ALTER TABLE projects ADD COLUMN snippets_access_level text NOT NULL DEFAULT 'enabled'
    CHECK (snippets_access_level IN ('disabled', 'private', 'enabled'));
