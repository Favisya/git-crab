# shellcheck shell=bash
# CE 19.6.2 personal projects. Recover the acknowledged delivery, never enqueue it.
ce -c "SELECT json_build_object('webhook',(SELECT json_build_object('id',id,'project_id',project_id,
    'created_at',created_at AT TIME ZONE 'UTC','alert_status','executable','custom_webhook_template',custom_webhook_template,
    'name',name,'description',description,'push_events_branch_filter',push_events_branch_filter,'branch_filter_strategy','wildcard',
    'token_present',encrypted_token IS NOT NULL,'signing_token_present',signing_token IS NOT NULL,
    'enable_ssl_verification',enable_ssl_verification,'push_events',push_events,'issues_events',issues_events,
    'merge_requests_events',merge_requests_events,'tag_push_events',tag_push_events,'note_events',note_events,
    'confidential_note_events',confidential_note_events,'releases_events',releases_events,'wiki_page_events',wiki_page_events,
    'pipeline_events',pipeline_events,'job_events',job_events,'deployment_events',deployment_events,
    'confidential_issues_events',confidential_issues_events,'ciphertext',encrypted_url,'iv',encrypted_url_iv,
    'custom_headers',encode(encrypted_custom_headers,'base64'),'custom_headers_iv',encode(encrypted_custom_headers_iv,'base64'),
    'url_variables',encode(encrypted_url_variables,'base64'),'url_variables_iv',encode(encrypted_url_variables_iv,'base64'))
    FROM web_hooks WHERE project_id=$git_id AND branch_filter_strategy=0 AND recent_failures=0 AND disabled_until IS NULL
      AND NOT (coalesce(resource_access_token_events,false) OR coalesce(resource_deploy_token_events,false)
      OR coalesce(feature_flag_events,false) OR coalesce(emoji_events,false) OR coalesce(milestone_events,false)
      OR coalesce(repository_update_events,false) OR coalesce(vulnerability_events,false) OR coalesce(duo_flow_callback_enabled,false))),
    'wiki', (SELECT json_build_object('ciphertext',encode(encrypted_properties,'base64'),'iv',encode(encrypted_properties_iv,'base64'))
        FROM integrations WHERE project_id=$ui_id AND active AND type_new='Integrations::ExternalWiki'),
    'delivery',(SELECT row_to_json(d) FROM web_hook_logs_daily d WHERE project_id=$git_id))" > "$source/destinations"
tar -xOf "$dir/ce.tar" gitlab-secrets.json | ruby tools/ce/migration/forward-destinations.rb "$source"
"$FORGE_BIN" import-project-webhooks "${git_target[@]}" --source-project "$git_id" --source-instance "$E7_LABEL" \
    --source "$source/hook" < "$source/mapping" > "$work/hook.json"

ce -c "SELECT json_build_object(
    'board',(SELECT json_build_object('id',id,'name',name) FROM boards WHERE project_id=$ui_id),
    'environment',(SELECT json_build_object('id',id,'name',name,'slug',slug,'tier',CASE tier WHEN 1 THEN 'staging' END,
        'state',state,'auto_stop_setting',CASE auto_stop_setting WHEN 0 THEN 'always' END,
        'created_at',created_at AT TIME ZONE 'UTC','updated_at',updated_at AT TIME ZONE 'UTC',
        'auto_stop_at',auto_stop_at,'description',description,'external_url',external_url)
        FROM environments WHERE project_id=$git_id),
    'subscription',(SELECT json_build_object('user',s.user_id,'iid',i.iid,'subscribed',s.subscribed)
        FROM subscriptions s JOIN issues i ON i.id=s.subscribable_id AND s.subscribable_type='Issue'
        WHERE i.project_id=$ui_id),
    'last_iid',(SELECT last_value FROM internal_ids WHERE namespace_id=
        (SELECT project_namespace_id FROM projects WHERE id=$ui_id) AND usage=0))" > "$source/relations"
jq -e --slurpfile m "$manifest" '.board.name=="Delivery" and .environment.name=="staging"
    and .subscription.subscribed==false and .last_iid==$m[0].marker.deleted' "$source/relations" >/dev/null

target_db -v git="$git_id" -v ui="$ui_id" -v relations="$(<"$source/relations")" -v event="$(<"$source/event")" <<'SQL'
BEGIN;
CREATE TEMP TABLE transfer ON COMMIT DROP AS
SELECT (SELECT id FROM projects WHERE api_id=:'git') AS git,(SELECT id FROM projects WHERE api_id=:'ui') AS ui,
    :'relations'::jsonb AS data, :'event'::jsonb AS event;
INSERT INTO project_boards (id,project_id,name) OVERRIDING SYSTEM VALUE
SELECT (data#>>'{board,id}')::bigint,ui,data#>>'{board,name}' FROM transfer;
INSERT INTO ci_environments OVERRIDING SYSTEM VALUE
SELECT e.id,t.git,e.name,e.slug,e.tier,e.external_url,e.description,e.state,e.auto_stop_setting,e.auto_stop_at,e.created_at,e.updated_at
FROM transfer t CROSS JOIN LATERAL jsonb_populate_record(NULL::ci_environments,t.data->'environment') e;
INSERT INTO thread_subscriptions(username,project_id,issue_iid,subscribed)
SELECT a.username,t.ui,i.iid,(data#>>'{subscription,subscribed}')::boolean
FROM transfer t JOIN gitlab_account_imports a ON a.source_user=(data#>>'{subscription,user}')::bigint
JOIN issues i ON i.project_id=t.ui AND i.iid=(data#>>'{subscription,iid}')::bigint;
UPDATE issue_counters SET last_iid=(data->>'last_iid')::bigint FROM transfer WHERE project_id=ui;
INSERT INTO project_webhook_events OVERRIDING SYSTEM VALUE
SELECT e.id,h.target_hook,e.url,e.trigger,e.request_headers,e.request_data,e.response_headers,e.response_body,
    e.execution_duration,e.response_status,e.created_at
FROM transfer t CROSS JOIN LATERAL jsonb_populate_record(NULL::project_webhook_events,t.event) e
JOIN gitlab_project_webhook_imports h ON h.target_project=t.git AND h.source_id=(t.event->>'web_hook_id')::bigint;
DO $$
BEGIN
    IF (SELECT count(*) FROM thread_subscriptions)<>1 OR (SELECT count(*) FROM project_webhook_events)<>1
        OR NOT EXISTS (SELECT FROM issue_counters,transfer WHERE project_id=ui AND last_iid=(data->>'last_iid')::bigint)
        THEN RAISE EXCEPTION 'Missing CE links'; END IF;
    PERFORM setval(pg_get_serial_sequence('project_boards','id'),max(id)) FROM project_boards;
    PERFORM setval(pg_get_serial_sequence('ci_environments','id'),max(id)) FROM ci_environments;
    PERFORM setval(pg_get_serial_sequence('project_webhook_events','id'),max(id)) FROM project_webhook_events;
END $$;
COMMIT;
SQL
