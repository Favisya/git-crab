ALTER TABLE ci_project_runners ADD COLUMN access_level text NOT NULL DEFAULT 'not_protected'
    CHECK (access_level IN ('not_protected', 'ref_protected'));

CREATE OR REPLACE FUNCTION forge_runner_details(r ci_project_runners, origin text) RETURNS jsonb
LANGUAGE sql STABLE STRICT AS $$
    SELECT forge_runner_entity(r, origin) || jsonb_build_object(
        'maximum_timeout',r.maximum_timeout,'tag_list',r.tags,'run_untagged',r.run_untagged,
        'access_level',r.access_level,'token_expires_at',NULL)
$$;

CREATE FUNCTION forge_job_has_online_runner(pipeline_project uuid, protected_ref boolean, job_tags text[])
RETURNS boolean LANGUAGE sql STABLE STRICT AS $$
    SELECT EXISTS (
        SELECT FROM ci_project_runners r WHERE r.project_id=pipeline_project AND NOT r.paused
            AND job_tags<@r.tags AND (r.run_untagged OR cardinality(job_tags)>0)
            AND (r.access_level='not_protected' OR protected_ref)
            AND EXISTS (
                SELECT FROM ci_runner_managers m WHERE m.runner_id=r.id AND m.contacted_at>now()-interval '2 hours'
            )
    )
$$;
