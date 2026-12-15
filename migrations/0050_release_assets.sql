CREATE TABLE release_links (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    release_id uuid NOT NULL REFERENCES project_releases(id) ON DELETE CASCADE,
    name text NOT NULL,
    url text NOT NULL,
    link_type text NOT NULL CHECK (link_type IN ('other','runbook','image','package')),
    filepath text,
    UNIQUE(release_id,name), UNIQUE(release_id,url), UNIQUE(release_id,filepath)
);
CREATE INDEX release_links_order ON release_links(release_id,id DESC);
ALTER TABLE project_releases ADD UNIQUE(project_id,id);
CREATE TABLE release_milestones (
    project_id uuid NOT NULL,
    release_id uuid NOT NULL,
    milestone_id bigint NOT NULL,
    PRIMARY KEY(release_id,milestone_id),
    FOREIGN KEY(project_id,release_id) REFERENCES project_releases(project_id,id) ON DELETE CASCADE,
    FOREIGN KEY(project_id,milestone_id) REFERENCES project_milestones(project_id,id) ON DELETE CASCADE
);
