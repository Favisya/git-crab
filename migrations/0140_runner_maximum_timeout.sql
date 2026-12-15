ALTER TABLE ci_project_runners ADD COLUMN maximum_timeout integer CHECK (maximum_timeout >= 600);

CREATE FUNCTION forge_runner_details(r ci_project_runners, origin text) RETURNS jsonb
LANGUAGE sql STABLE STRICT AS $$
    SELECT forge_runner_entity(r, origin) || jsonb_build_object(
        'maximum_timeout',r.maximum_timeout,'tag_list',r.tags,'run_untagged',r.run_untagged,
        'token_expires_at',NULL)
$$;
