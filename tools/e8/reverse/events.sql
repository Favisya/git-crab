-- Restore the event history directly. Replaying state-changing requests would
-- notify users and submit fresh webhook jobs for the original transitions.
BEGIN;
CREATE TEMP TABLE issue_map ON COMMIT DROP AS
SELECT * FROM json_to_recordset(:'issues'::json)
 AS mapped(target bigint, source bigint, project_id bigint, iid bigint, created_at timestamptz, last_iid bigint);
CREATE TEMP TABLE imported_events ON COMMIT DROP AS
SELECT m.target AS issue_id, i.namespace_id, u.id AS user_id,
       CASE e.state WHEN 'closed' THEN 2 WHEN 'reopened' THEN 5 END AS state,
       e.created_at AT TIME ZONE 'UTC' AS created_at
FROM json_to_recordset(:'events'::json) AS e(issue_id bigint,author text,state text,created_at timestamptz)
JOIN issue_map m ON m.source=e.issue_id JOIN issues i ON i.id=m.target
JOIN users u ON u.username=e.author;
LOCK TABLE resource_state_events IN SHARE ROW EXCLUSIVE MODE;
INSERT INTO resource_state_events(issue_id,namespace_id,user_id,state,created_at)
SELECT e.* FROM imported_events e WHERE NOT EXISTS (
   SELECT FROM resource_state_events a WHERE a.issue_id=e.issue_id AND a.created_at=e.created_at
) ORDER BY created_at;
DO $$
BEGIN
   IF (SELECT count(*) FROM imported_events)<>44 OR EXISTS (
      (SELECT issue_id,namespace_id,user_id,state,created_at FROM resource_state_events WHERE issue_id IN (SELECT target FROM issue_map)
       EXCEPT ALL TABLE imported_events)
      UNION ALL
      (TABLE imported_events EXCEPT ALL
       SELECT issue_id,namespace_id,user_id,state,created_at FROM resource_state_events WHERE issue_id IN (SELECT target FROM issue_map))
   ) THEN RAISE EXCEPTION 'Divergent issue history'; END IF;
END $$;
UPDATE issues i SET created_at=m.created_at AT TIME ZONE 'UTC'
FROM issue_map m WHERE i.id=m.target;
-- Deleted issues still reserve their IID. Never recycle their links.
UPDATE internal_ids s SET last_value=greatest(s.last_value,m.last_iid)
FROM issue_map m JOIN issues i ON i.id=m.target
WHERE s.usage=0 AND s.namespace_id=i.namespace_id;
COMMIT;
