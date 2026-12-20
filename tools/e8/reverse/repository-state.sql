-- Validate the only variable parts of the frozen workload before adding
-- their counts to the schema manifest. No write access to the source.
WITH populated AS (
    SELECT id, name FROM projects WHERE name IN (:'label'||'-git', :'label'||'-registry', :'label'||'-ci')
), measurements AS (
    SELECT p.name, t.kind, t.job_id, t.generation, t.due_at, u.*
    FROM populated p FULL JOIN project_repository_usage u ON u.project_id=p.id
    FULL JOIN project_repository_tasks t ON t.project_id=p.id
), granted AS (
    SELECT e.* FROM push_events e JOIN projects p ON p.id=e.project_id
    WHERE p.name=:'label'||'-git' AND e.branch=:'label'||'-granted'
      AND NOT e.tag AND e.commit_count=0
), ci_proof AS (
    SELECT e.id FROM push_events e JOIN populated p ON p.id=e.project_id
    JOIN ci_pipelines c ON c.project_id=e.project_id AND c.push_receipt=e.receipt
    WHERE p.name=:'label'||'-ci' AND e.branch='e8-proof-a' AND NOT e.tag
      AND e.old_oid IS NULL AND e.new_oid=:'ci_head' AND e.commit_count=0
      AND e.actor=(SELECT username FROM accounts WHERE username LIKE '%owner')
      AND c.iid=2 AND c.source='push' AND c.status='success' AND NOT c.tag
      AND c.actor=e.actor AND c.branch=e.branch AND c.sha=e.new_oid
), checked AS (
    SELECT (SELECT count(*) FROM push_events) AS pushes,
           (SELECT count(*) FROM project_repository_usage) AS measured,
           (SELECT count(*) FROM project_repository_tasks) AS pending
    WHERE (SELECT count(*) FROM populated)=3 AND (SELECT count(*) FROM measurements)=3
      AND NOT EXISTS (SELECT FROM measurements WHERE name IS NULL OR
        CASE WHEN job_id IS NOT NULL THEN
            kind<>'measure' OR generation<=0 OR job_id='' OR due_at IS NULL
        ELSE project_id IS NULL OR repository_size<=0 OR measured_at IS NULL
            OR commit_count<>CASE WHEN name=:'label'||'-git' THEN 64 ELSE 1 END
            OR lfs_objects_size<>CASE WHEN name=:'label'||'-registry' THEN 65536 ELSE 0 END
            OR (wiki_size>0)<>(name=:'label'||'-git') END)
      AND (SELECT count(*) FROM ci_proof)=:ci_push
      AND (SELECT count(*) FROM push_events WHERE branch='e8-proof-a')=:ci_push
      AND (SELECT count(*) FROM push_events
           WHERE branch NOT IN (:'label'||'-granted','e8-proof-a') AND new_oid IS NOT NULL)=79
)
SELECT name, n FROM checked
CROSS JOIN LATERAL (VALUES ('push_events',pushes), ('project_repository_tasks',pending),
                           ('project_repository_usage',measured)) counts(name,n)
WHERE n>0 AND ((pushes=79 AND :ci_push=0) OR (pushes=81+:ci_push AND EXISTS (
    SELECT FROM granted c JOIN granted d ON c.new_oid=d.old_oid
    WHERE c.old_oid IS NULL AND d.new_oid IS NULL AND c.new_oid=:'head'
      AND c.id<d.id AND c.created_at<=d.created_at
      AND c.actor=(SELECT username FROM accounts WHERE username LIKE '%outsider')
      AND d.actor=(SELECT username FROM accounts WHERE username LIKE '%owner')
)));
