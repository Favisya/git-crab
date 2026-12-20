-- CE coalesces the 32 Git branches, but records both CI branches separately
-- even when they point to the same commit. Restore original push authors.
BEGIN;
SET LOCAL TIME ZONE 'UTC';
LOCK TABLE events, push_event_payloads IN SHARE ROW EXCLUSIVE MODE;
CREATE TEMP TABLE source_pushes ON COMMIT DROP AS
SELECT p.id AS source, (:'project_map'::jsonb->'projects'->p.project_id->>'id')::bigint AS project_id,
       u.id AS author_id, p.created_at, p.commit_count,
       CASE WHEN p.old_oid IS NULL THEN 0 WHEN p.new_oid IS NULL THEN 1 ELSE 2 END AS action,
       p.tag::integer AS ref_type, decode(p.old_oid,'hex') AS commit_from, decode(p.new_oid,'hex') AS commit_to,
       p.branch AS ref, p.commit_title, row_number() OVER (PARTITION BY p.project_id,p.tag ORDER BY p.id) AS ordinal
FROM json_to_recordset(:'pushes'::json) p(id bigint, project_id text, actor text, created_at timestamptz,
    commit_count bigint, tag boolean, branch text, old_oid text, new_oid text, commit_title text)
LEFT JOIN users u ON u.username=p.actor;
CREATE TEMP VIEW applied AS
    SELECT e.project_id,e.author_id,e.created_at,p.commit_count,p.action,p.ref_type,p.commit_from,p.commit_to,
           p.ref,p.commit_title FROM push_event_payloads p JOIN events e ON p.event_id=e.id AND p.project_id=e.project_id
    WHERE e.action=5;
CREATE TEMP VIEW expected AS
    SELECT project_id,author_id,created_at,commit_count,action,ref_type,commit_from,commit_to,ref,commit_title FROM source_pushes;
CREATE TEMP VIEW proof AS
    SELECT e.source FROM source_pushes e JOIN source_pushes m USING(project_id,commit_to)
    WHERE e.project_id=:ci AND e.ref='e8-proof-a' AND e.author_id=:owner
      AND e.action=0 AND e.ref_type=0 AND e.commit_count=0
      AND m.ordinal=1 AND m.ref='main' AND m.ref_type=0 AND m.action=0 AND m.source<e.source;
-- Materialize the association before replacing the initial mirror payloads.
CREATE TEMP TABLE mirror ON COMMIT DROP AS
SELECT p.event_id,s.source
FROM push_event_payloads p JOIN events e ON p.event_id=e.id AND p.project_id=e.project_id
JOIN source_pushes s ON p.project_id=s.project_id AND p.ref_type=s.ref_type
WHERE e.action=5 AND p.action=0 AND (s.ordinal=1 OR s.source IN (TABLE proof))
  AND ((p.project_id=:git_id AND p.ref_type=0 AND p.ref_count=32)
       OR (p.commit_to=s.commit_to AND p.ref=s.ref));
DO $$
DECLARE
   extra integer := (SELECT count(*) FROM proof);
BEGIN
   IF extra NOT IN (0,1) OR (SELECT count(*) FROM source_pushes WHERE ref='e8-proof-a')<>extra OR
      NOT ((extra=0 AND (SELECT count(*) FROM source_pushes)=79) OR
           (SELECT count(*) FROM source_pushes)=81+extra) OR
      EXISTS(SELECT FROM source_pushes WHERE project_id IS NULL OR author_id IS NULL
          OR (commit_from IS NULL AND commit_to IS NULL))
   THEN RAISE EXCEPTION 'Missing push source'; END IF;
   IF (SELECT count(*) FROM applied)=4+extra THEN
       -- The only entries on this disposable destination must be the mirror push.
       IF (SELECT count(*) FROM mirror)<>4+extra OR
          (SELECT count(DISTINCT event_id) FROM mirror)<>4+extra OR
          (SELECT count(DISTINCT source) FROM mirror)<>4+extra
       THEN RAISE EXCEPTION 'Unexpected push history before recovery'; END IF;
       UPDATE events e SET created_at=s.created_at, updated_at=s.created_at,author_id=s.author_id
       FROM mirror m JOIN source_pushes s USING(source) WHERE e.id=m.event_id;
       UPDATE push_event_payloads p SET ref=s.ref,ref_count=NULL,commit_count=s.commit_count,commit_from=s.commit_from,
           commit_to=s.commit_to,commit_title=s.commit_title,action=s.action
       FROM mirror m JOIN source_pushes s USING(source) WHERE p.event_id=m.event_id;
       WITH added AS (
           INSERT INTO events(project_id,author_id,action,created_at,updated_at)
             SELECT project_id,author_id,5,created_at,created_at FROM source_pushes
             WHERE source NOT IN (SELECT source FROM mirror) ORDER BY source
             RETURNING id,project_id,created_at
       )
       INSERT INTO push_event_payloads(event_id,project_id,commit_count,action,ref_type,commit_from,commit_to,ref,commit_title)
       SELECT a.id,a.project_id,s.commit_count,s.action,s.ref_type,s.commit_from,s.commit_to,s.ref,s.commit_title
       FROM added a JOIN source_pushes s USING(project_id,created_at);
   END IF;
   IF EXISTS ((TABLE expected EXCEPT ALL TABLE applied) UNION ALL (TABLE applied EXCEPT ALL TABLE expected))
   THEN RAISE EXCEPTION 'Divergent push history'; END IF;
END $$;
CREATE TEMP TABLE expected_visits ON COMMIT DROP AS
SELECT (:'project_map'::jsonb->'projects'->v.project_id->>'id')::bigint AS entity_id,
       u.id AS user_id, v.visited_at
FROM json_to_recordset(:'visit'::json) v(project_id text,username text,visited_at timestamptz)
LEFT JOIN users u ON u.username=v.username;
LOCK TABLE projects_visits IN SHARE ROW EXCLUSIVE MODE;
INSERT INTO projects_visits(entity_id,user_id,visited_at)
SELECT * FROM expected_visits WHERE NOT EXISTS (SELECT FROM projects_visits);
DO $$ BEGIN
    IF EXISTS ((TABLE expected_visits EXCEPT ALL SELECT entity_id,user_id,visited_at FROM projects_visits)
       UNION ALL (SELECT entity_id,user_id,visited_at FROM projects_visits EXCEPT ALL TABLE expected_visits))
       OR EXISTS (SELECT FROM expected_visits WHERE entity_id IS NULL OR user_id IS NULL)
    THEN RAISE EXCEPTION 'Divergent project visit history'; END IF;
END $$;
SELECT json_agg(json_build_object('source',s.source,'target',e.id) ORDER BY s.source)
FROM source_pushes s JOIN events e USING(project_id,author_id,created_at) WHERE e.action=5;
COMMIT;
