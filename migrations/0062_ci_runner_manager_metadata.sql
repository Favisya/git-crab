ALTER TABLE ci_runner_managers
    ADD COLUMN id bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    ADD COLUMN version text,
    ADD COLUMN revision text,
    ADD COLUMN platform text,
    ADD COLUMN architecture text,
    ADD COLUMN ip_address inet;

CREATE FUNCTION forge_runner_entity(r ci_project_runners, origin text) RETURNS jsonb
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
        'online',coalesce(m.seen>now()-interval '2 hours',false),
        'status',CASE WHEN m.seen IS NULL THEN 'never_contacted' WHEN m.seen>now()-interval '2 hours' THEN 'online' ELSE 'offline' END)
    FROM accounts u CROSS JOIN (SELECT max(contacted_at) seen FROM ci_runner_managers WHERE runner_id=r.id) m
    WHERE u.username=r.creator
$$;

-- Track actual time spent eligible for pickup. Existing jobs lack a separate transition timestamp.
ALTER TABLE ci_jobs ADD COLUMN pending_at timestamptz;
UPDATE ci_jobs SET pending_at=created_at WHERE status IN ('pending','running','success','failed');
