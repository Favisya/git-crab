#!/usr/bin/env bash
# Verify CE's application-scoped allocators and database sequence high water
# marks without advancing either. A deleted issue still reserves its old IID.
source "$(dirname "$0")/env.sh"
cd "$FBASE"
ci=$(jq -er .id ci.project)
last=$(source_sql -c 'SELECT max(iid) FROM ci_pipelines')
[[ $last == 22 ]]
target_sql -v issues="$(<issue-map)" -v review="$(<review-map)" -v ci="$ci" -v last="$last" >allocators <<'SQL'
BEGIN READ ONLY;
WITH required AS (
    SELECT DISTINCT 0 AS usage, NULL::bigint AS project_id, i.namespace_id, m.last_iid
    FROM json_to_recordset(:'issues'::json) m(target bigint,project_id bigint,iid bigint,last_iid bigint)
    JOIN issues i ON i.id=m.target AND i.iid=m.iid AND i.project_id=m.project_id
    UNION ALL SELECT 1,(:'review'::json->>'project_id')::bigint,NULL,(:'review'::json->>'iid')::bigint
    UNION ALL SELECT 5,:'ci'::bigint,NULL,:'last'::bigint
)
SELECT 'scoped', count(*), count(*) FILTER(WHERE s.last_value=r.last_iid)
FROM required r LEFT JOIN internal_ids s ON s.usage=r.usage AND s.namespace_id IS NOT DISTINCT FROM r.namespace_id
 AND s.project_id IS NOT DISTINCT FROM r.project_id;
SELECT 'pipeline_iids',count(*),max(iid) FROM p_ci_pipeline_iids WHERE project_id=:'ci';
-- CI and partitioned hook histories use triggers in this revision of CE.
WITH tracked AS (
    SELECT unnest(ARRAY['users','namespaces','projects','routes','keys','members','issues','resource_state_events',
        'events','merge_requests','merge_request_diffs','notes','boards','lists','environments','snippets','uploads',
        'releases','integrations','web_hooks','web_hook_logs_daily','lfs_objects','lfs_objects_projects',
        'packages_packages','packages_package_files','container_repositories','p_ci_builds','p_ci_job_artifacts',
        'p_ci_pipelines','p_ci_stages','protected_branches','internal_ids']) AS rel
)
SELECT format('SELECT %L, max(id), %s FROM %I',rel,coalesce(s.last_value,0),rel)
FROM tracked t LEFT JOIN pg_sequences s
 ON s.schemaname='public' AND s.sequencename=regexp_replace(t.rel,'^p_','')||'_id_seq'
ORDER BY rel
\gexec
COMMIT;
SQL
awk -F'|' '
    NR==1 {if ($0 != "scoped|4|4") exit 1; next}
    NR==2 {if ($0 != "pipeline_iids|22|22") exit 1; next}
    NF!=3 || $2+0<1 || $3+0<$2+0 {print "Invalid sequence for " $1 > "/dev/stderr"; exit 1}
    END {if (NR!=34) exit 1}
' allocators
