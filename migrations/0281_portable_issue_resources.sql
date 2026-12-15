-- Keep the optional resource receipt independent of the legacy issue digest.
-- Once applied, a removed Zoom link must stay removed on retries.
ALTER TABLE gitlab_issue_imports ADD COLUMN resources_fingerprint bytea;

-- Design objects are never reachable via the code repository or project LFS API.
CREATE TABLE project_design_bundles (
    project_id uuid PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    bundle bytea NOT NULL,
    versions integer NOT NULL CHECK (versions > 0)
);

CREATE TABLE issue_designs (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    iid bigint NOT NULL CHECK (iid > 0),
    filename text NOT NULL,
    relative_position integer,
    UNIQUE (issue_id, filename),
    UNIQUE (issue_id, iid),
    UNIQUE (issue_id, id)
);

CREATE TABLE issue_design_versions (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    issue_id bigint NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    sha text NOT NULL CHECK (sha ~ '^[0-9a-f]{40}$'),
    author text NOT NULL REFERENCES accounts(username) ON UPDATE CASCADE,
    created_at timestamptz NOT NULL,
    UNIQUE (issue_id, sha),
    UNIQUE (issue_id, id)
);

CREATE TABLE issue_design_actions (
    issue_id bigint NOT NULL,
    version_id bigint NOT NULL,
    design_id bigint NOT NULL,
    event text NOT NULL CHECK (event IN ('creation','modification','deletion')),
    oid text CHECK (oid ~ '^[0-9a-f]{64}$'),
    content bytea,
    CHECK ((event='deletion')=(oid IS NULL) AND (oid IS NULL)=(content IS NULL)),
    FOREIGN KEY (issue_id, version_id) REFERENCES issue_design_versions(issue_id,id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, design_id) REFERENCES issue_designs(issue_id,id) ON DELETE CASCADE,
    PRIMARY KEY (design_id, version_id)
);
CREATE INDEX issue_design_actions_by_version ON issue_design_actions(version_id);

-- Match the latest action at or before the requested version, also for
-- unchanged files, without confusing a deletion with an earlier revision.
CREATE FUNCTION forge_issue_designs(viewer text, pid uuid, issue bigint, version bigint)
RETURNS TABLE(design_id bigint, filename text, iid bigint, event text,
              sha text, base_sha text, action_version bigint, position_value integer)
LANGUAGE SQL STABLE AS $$
    WITH selected AS (
        SELECT v.id,v.sha,v.issue_id,i.iid
        FROM forge_readable_issues(viewer,pid) i
        JOIN issue_design_versions v ON v.issue_id=i.id
        WHERE i.id=issue AND (version IS NULL OR v.id=version)
        ORDER BY v.id DESC LIMIT 1
    )
    SELECT d.id,d.filename,s.iid,
        CASE WHEN a.version_id=s.id THEN a.event ELSE 'none' END,
        s.sha,coalesce((SELECT p.sha FROM issue_design_versions p WHERE p.issue_id=s.issue_id
            AND p.id<s.id ORDER BY p.id DESC LIMIT 1),repeat('0',40)),
        a.version_id,d.relative_position
    FROM selected s JOIN issue_designs d ON d.issue_id=s.issue_id
    JOIN LATERAL (
        SELECT da.version_id,da.event FROM issue_design_actions da
        WHERE da.design_id=d.id AND da.version_id<=s.id ORDER BY da.version_id DESC LIMIT 1
    ) a ON a.event<>'deletion'
$$;
