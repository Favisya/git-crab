WITH visible AS MATERIALIZED (
    SELECT access.id, access.api_id, access.owner||'/'||access.name AS path
    FROM project_access access
    WHERE access.actor=$1 AND ($2='your_projects' OR $2='your_activity'
        OR ($2='starred' AND EXISTS(SELECT FROM project_stars s WHERE s.project_id=access.id AND s.username=$1)))
), activity AS (
    SELECT p.api_id AS project_number, p.path, e.actor, e.created_at,
        (CASE WHEN e.new_oid IS NULL THEN 'deleted ' WHEN e.old_oid IS NULL THEN 'pushed new ' ELSE 'pushed to ' END
         || CASE WHEN e.tag THEN 'tag' ELSE 'branch' END) AS action,
        e.branch AS title, NULL::text AS item_path, e.id AS sequence
    FROM visible p JOIN push_events e ON e.project_id=p.id
    WHERE $2 <> 'your_activity' OR e.actor=$1
    UNION ALL
    SELECT p.api_id,p.path,e.actor,e.created_at,
        (CASE WHEN e.action='accepted' THEN 'accepted merge request' ELSE 'opened merge request' END),
        '!'||r.iid||' '||r.title,'/-/merge_requests/'||r.iid,e.id
    FROM visible p JOIN reviews r ON r.project_id=p.id JOIN review_activity e ON e.review_id=r.id
    WHERE ($2 <> 'your_activity' OR e.actor=$1) AND forge_merge_requests_available(r.project_id,$1)
    UNION ALL
    SELECT p.api_id,p.path,i.author,i.created_at,'opened issue','#'||i.iid||' '||i.title,'/-/work_items/'||i.iid,i.id
    FROM visible p JOIN LATERAL forge_readable_issues($1,p.id) i ON true
    WHERE $2 <> 'your_activity' OR i.author=$1
    UNION ALL
    SELECT p.api_id,p.path,n.author,n.created_at,'commented on issue','#'||i.iid||' '||i.title,'/-/work_items/'||i.iid,n.id
    FROM visible p JOIN issues i ON i.project_id=p.id JOIN issue_notes n ON n.issue_id=i.id
    WHERE ($2 <> 'your_activity' OR n.author=$1)
      AND (NOT n.internal OR forge_can_read_internal_issue_notes($1,i.project_id))
      AND EXISTS(SELECT FROM forge_readable_issues($1,i.project_id) v WHERE v.id=i.id)
)
SELECT coalesce(jsonb_agg(to_jsonb(items) ORDER BY created_at DESC, sequence DESC, action, project_number),'[]'::jsonb)
FROM (SELECT * FROM activity ORDER BY created_at DESC, sequence DESC, action, project_number LIMIT 20 OFFSET $3) items
