CREATE FUNCTION forge_filtered_project_runners(project uuid, paused_filter boolean, status_filter text)
RETURNS SETOF ci_project_runners LANGUAGE sql STABLE AS $$
    SELECT r.* FROM ci_project_runners r
    WHERE r.project_id=project AND (paused_filter IS NULL OR r.paused=paused_filter)
      AND CASE
        WHEN status_filter IS NULL THEN true
        WHEN status_filter='active' THEN NOT r.paused
        WHEN status_filter='paused' THEN r.paused
        ELSE (SELECT CASE status_filter
            WHEN 'online' THEN m.seen>now()-interval '2 hours'
            WHEN 'offline' THEN m.seen<=now()-interval '2 hours'
            WHEN 'never_contacted' THEN m.seen IS NULL
            WHEN 'stale' THEN greatest(r.created_at,m.seen)<=now()-interval '7 days'
            ELSE false END
            FROM (SELECT max(contacted_at) seen FROM ci_runner_managers WHERE runner_id=r.id) m)
      END
$$;

CREATE OR REPLACE FUNCTION forge_runner_entity(r ci_project_runners, origin text) RETURNS jsonb
LANGUAGE sql STABLE STRICT AS $$
    SELECT jsonb_build_object(
        'id',r.id,'uuid',r.uuid,'created_at',r.created_at,
        'created_by',jsonb_build_object('id',u.api_id,'username',u.username,'name',u.username,
            'state','active','locked',false,'avatar_url',origin||'api/v4/users/'||u.api_id||'/avatar',
            'web_url',origin||'?profile='||u.api_id),
        'description',nullif(r.description,''),'runner_type','project_type','active',NOT r.paused,
        'paused',r.paused,'is_shared',false,'ip_address',NULL,'name',NULL,
        'job_execution_status',CASE WHEN EXISTS(SELECT FROM ci_jobs WHERE runner_id=r.id AND status='running')
            THEN 'active' ELSE 'idle' END,
        'online',m.seen>now()-interval '2 hours',
        'status',CASE
            WHEN greatest(r.created_at,m.seen)<=now()-interval '7 days' THEN 'stale'
            WHEN m.seen IS NULL THEN 'never_contacted'
            WHEN r.paused THEN 'paused'
            WHEN m.seen>now()-interval '2 hours' THEN 'online'
            ELSE 'offline' END)
    FROM accounts u CROSS JOIN (SELECT max(contacted_at) seen FROM ci_runner_managers WHERE runner_id=r.id) m
    WHERE u.username=r.creator
$$;
