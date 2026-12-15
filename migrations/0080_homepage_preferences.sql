CREATE TABLE user_statuses (
    username text PRIMARY KEY REFERENCES accounts(username) ON DELETE CASCADE,
    emoji text NOT NULL,
    message text CHECK (char_length(message) <= 100),
    availability text NOT NULL CHECK (availability IN ('not_set','busy')),
    clear_status_at timestamptz
);

CREATE TABLE recently_viewed_items (
    username text NOT NULL REFERENCES accounts(username) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('issue','review','wiki')),
    target_number bigint NOT NULL,
    viewed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (username,kind,project_id,target_number)
);
CREATE INDEX recent_items_by_time ON recently_viewed_items(username,kind,viewed_at DESC);
CREATE INDEX wiki_edits_by_page ON wiki_edits(project_id,page_id,seq DESC);

-- Keep only stable identifiers in visit history. Re-resolve the live title and
-- destination using the viewer's current permissions, including feature policy.
CREATE FUNCTION forge_recent_item(viewer text, pid uuid, item_kind text, number bigint)
RETURNS TABLE(title text, project_path text, suffix text) LANGUAGE SQL STABLE AS $$
    WITH readable AS (
        SELECT a.id,a.owner||'/'||a.name AS path,
            greatest(a.direct_level,a.group_level) IS NOT NULL AS member,p.wiki_access_level
        FROM forge_readable_projects(viewer) a JOIN projects p ON p.id=a.id WHERE a.id=pid
    )
    SELECT i.title,p.path,'/-/work_items/'||i.iid FROM readable p
        JOIN LATERAL forge_readable_issues(viewer,p.id) i ON i.iid=number WHERE item_kind='issue'
    UNION ALL
    SELECT r.title,p.path,'/-/merge_requests/'||r.iid FROM readable p
        JOIN reviews r ON r.project_id=p.id AND r.iid=number WHERE item_kind='review' AND p.member
    UNION ALL
    SELECT w.title,p.path,'/-/wikis/'||w.slug FROM readable p JOIN LATERAL (
        SELECT coalesce(nullif(e.front_matter->>'title',''),e.title) AS title,e.slug
        FROM wiki_edits e WHERE e.project_id=p.id AND e.page_id=number AND NOT e.removed
            AND NOT EXISTS (SELECT FROM wiki_edits later WHERE later.project_id=e.project_id
                AND later.slug=e.slug AND later.seq>e.seq)
        ORDER BY e.seq DESC LIMIT 1
    ) w ON true WHERE item_kind='wiki' AND (p.wiki_access_level='enabled' OR (p.wiki_access_level='private' AND p.member))
$$;
