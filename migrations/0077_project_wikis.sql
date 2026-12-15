ALTER TABLE projects ADD COLUMN wiki_access_level text NOT NULL DEFAULT 'enabled'
    CHECK (wiki_access_level IN ('enabled','private','disabled'));
CREATE SEQUENCE wiki_page_ids AS bigint;
CREATE TABLE wiki_commits (
    seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    sha text NOT NULL,
    UNIQUE(project_id,sha)
);
CREATE INDEX wiki_project_head ON wiki_commits(project_id,seq DESC);
CREATE TABLE wiki_edits (
    seq bigint NOT NULL REFERENCES wiki_commits(seq) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    file_path text NOT NULL, slug text NOT NULL, page_id bigint NOT NULL,
    title text NOT NULL, format text NOT NULL, content text NOT NULL,
    front_matter jsonb NOT NULL, removed boolean NOT NULL,
    PRIMARY KEY(seq,slug)
);
CREATE INDEX wiki_page_history ON wiki_edits(project_id,slug,seq DESC);

ALTER TABLE project_repository_usage ADD COLUMN wiki_size bigint NOT NULL DEFAULT 0;
CREATE TRIGGER queue_wiki_measurement AFTER INSERT ON wiki_commits
FOR EACH ROW EXECUTE FUNCTION forge_queue_repository_measurement();
