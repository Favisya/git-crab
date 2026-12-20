WITH active AS (
    SELECT c.id,r.api_id,c.assigned AND ($4 OR r.author=$1) AS assigned,c.requested AND c.id<>ALL($3) AS requested,r.updated_at,
        jsonb_build_object('title',r.title,'path',p.owner||'/'||p.name||'/-/merge_requests/'||r.iid,
            'project',n.name||' / '||p.display_name,'author',coalesce(a.display_name,a.username),
            'updated_at',r.updated_at) AS item
    FROM forge_home_review_candidates($1) c JOIN reviews r ON r.id=c.id
    JOIN projects p ON p.id=c.project_id JOIN namespaces n ON n.id=p.namespace_id
    JOIN accounts a ON a.username=r.author
    LEFT JOIN review_sources src ON src.review_id=r.id
    WHERE c.id<>ALL($2) AND NOT coalesce(src.detached,false)
      AND forge_merge_requests_available(r.project_id,$1)
), ranked AS (
    SELECT tab,api_id,item,row_number() OVER (PARTITION BY tab ORDER BY updated_at DESC,id DESC) AS pos
    FROM active CROSS JOIN (VALUES ('assigned'),('review')) t(tab)
    WHERE (tab='assigned' AND assigned) OR (tab='review' AND requested)
)
SELECT tab,count(*) AS total,
    coalesce(array_agg(api_id ORDER BY pos) FILTER(WHERE pos <= $5),'{}') AS ids,
    coalesce(jsonb_agg(item ORDER BY pos) FILTER(WHERE pos <= $5),'[]'::jsonb) AS items
FROM ranked GROUP BY tab
