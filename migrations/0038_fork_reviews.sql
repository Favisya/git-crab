CREATE TABLE review_sources (
    review_id uuid PRIMARY KEY REFERENCES reviews(id) ON DELETE CASCADE,
    source_project_id uuid NOT NULL REFERENCES projects(id),
    initial_sha text CHECK (initial_sha ~ '^[0-9a-f]{40}$'),
    detached boolean NOT NULL DEFAULT false
);
CREATE INDEX review_sources_project ON review_sources(source_project_id,review_id);

CREATE FUNCTION forge_same_fork_network(first_id uuid, second_id uuid) RETURNS boolean
LANGUAGE sql STABLE AS $$
    WITH RECURSIVE ancestors(origin,id) AS (
        VALUES(first_id,first_id),(second_id,second_id)
        UNION SELECT a.origin,f.parent_id FROM ancestors a JOIN project_forks f ON f.project_id=a.id
    )
    SELECT EXISTS(SELECT FROM ancestors a JOIN ancestors b USING(id)
                  WHERE a.origin=first_id AND b.origin=second_id)
$$;
