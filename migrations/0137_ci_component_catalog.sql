CREATE TABLE ci_catalog_projects (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE
);

CREATE TABLE ci_catalog_versions (
    project_id uuid NOT NULL REFERENCES ci_catalog_projects(project_id) ON DELETE CASCADE,
    release_id uuid PRIMARY KEY,
    major integer NOT NULL,
    minor integer NOT NULL,
    patch integer NOT NULL,
    prerelease text,
    version text NOT NULL,
    FOREIGN KEY (project_id, release_id)
        REFERENCES project_releases(project_id, id) ON DELETE CASCADE
);

CREATE INDEX ci_catalog_stable_versions
    ON ci_catalog_versions(project_id, major DESC, minor DESC, patch DESC)
    WHERE prerelease IS NULL;
