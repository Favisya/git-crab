CREATE TABLE gitlab_wiki_imports (
    target_project uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    source_project bigint NOT NULL CHECK (source_project > 0),
    source_sha text NOT NULL,
    source_level text NOT NULL CHECK (source_level IN ('enabled','private','disabled'))
);
