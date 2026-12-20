WITH visible AS MATERIALIZED (
    SELECT access.id, access.api_id, access.owner||'/'||access.name AS path
    FROM project_access access
    WHERE access.actor=$1 AND ($2='your_projects' OR $2='your_activity'
        OR ($2='starred' AND EXISTS(SELECT FROM project_stars s WHERE s.project_id=access.id AND s.username=$1)))
), activity AS (
    SELECT p.api_id AS project_number, p.path, e.actor, e.created_at,
        (CASE WHEN e.new_oid IS NULL THEN 'deleted ' WHEN e.old_oid IS NULL THEN 'pushed new ' ELSE 'pushed to ' END
         || CASE WHEN e.tag THEN 'tag' ELSE 'branch' END) AS action,
        e.branch AS title, NULL::text AS item_path, e.id AS sequence,
        'push' AS kind
    FROM visible p JOIN push_events e ON e.project_id=p.id
    WHERE $2 <> 'your_activity' OR e.actor=$1
    UNION ALL
    SELECT p.api_id,p.path,e.actor,e.created_at,
        (CASE WHEN e.action='accepted' THEN 'accepted merge request' ELSE 'opened merge request' END),
        '!'||r.iid||' '||r.title,'/-/merge_requests/'||r.iid,e.id,'merged'
    FROM visible p JOIN reviews r ON r.project_id=p.id JOIN review_activity e ON e.review_id=r.id
    WHERE ($2 <> 'your_activity' OR e.actor=$1) AND forge_merge_requests_available(r.project_id,$1)
    UNION ALL
    SELECT p.api_id,p.path,i.author,i.created_at,'opened issue','#'||i.iid||' '||i.title,'/-/work_items/'||i.iid,i.id,'issue'
    FROM visible p JOIN LATERAL forge_readable_issues($1,p.id) i ON true
    WHERE $2 <> 'your_activity' OR i.author=$1
    UNION ALL
    SELECT p.api_id,p.path,n.author,n.created_at,'commented on issue','#'||i.iid||' '||i.title,'/-/work_items/'||i.iid,n.id,'comments'
    FROM visible p JOIN issues i ON i.project_id=p.id JOIN issue_notes n ON n.issue_id=i.id
    WHERE ($2 <> 'your_activity' OR n.author=$1)
      AND (NOT n.internal OR forge_can_read_internal_issue_notes($1,i.project_id))
      AND EXISTS(SELECT FROM forge_readable_issues($1,i.project_id) v WHERE v.id=i.id)
)
SELECT e.*,a.api_id AS actor_id,coalesce(a.display_name,a.username) AS author,
    coalesce(p.display_name,p.name) AS project_name,n.name AS namespace
FROM activity e JOIN accounts a ON a.username=e.actor
JOIN projects p ON p.api_id=e.project_number JOIN namespaces n ON n.id=p.namespace_id
WHERE $4='all' OR e.kind=$4
ORDER BY e.created_at DESC,e.sequence DESC,e.action,e.project_number
LIMIT $5 OFFSET $3
