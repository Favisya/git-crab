#!/usr/bin/env bash
# Reconcile the synthetic webhook, delayed measurements and undelivered mail.
# Never replay the original delivery or send fixture mail.
set -euo pipefail
source tools/e8/reverse/env.sh
[[ $1 == import || $1 == verify ]]
source_sql > "$FBASE/queue-source.json" <<'SQL'
SELECT jsonb_build_object(
 'other', (SELECT count(*) FROM integration_deliveries) +
          (SELECT count(*) FROM pipeline_webhook_deliveries) +
          (SELECT count(*) FROM system_webhook_deliveries) +
          (SELECT count(*) FROM ci_junit_history_queue),
 'hooks',(SELECT jsonb_agg(to_jsonb(h)-'encrypted_token'-'encrypted_signing_token' ||
    jsonb_build_object('secret', encrypted_token IS NOT NULL OR encrypted_signing_token IS NOT NULL))
    FROM project_webhooks h),
 'events',(SELECT jsonb_agg(e) FROM project_webhook_events e),
 'mail',(SELECT jsonb_agg(to_jsonb(n)-'reply_digest'-'unsubscribe_digest') FROM notification_deliveries n),
 'tasks',COALESCE((SELECT jsonb_agg(t ORDER BY job_id) FROM project_repository_tasks t),'[]'::jsonb));
SQL
# Reject unsupported work before creating any hook. Preserve the actual delivered
# body verbatim (including source IDs), with a separate mapping to the CE issue.
jq -e --slurpfile map "$MAP" --slurpfile issues "$FBASE/issue-map" \
      --slurpfile review "$FBASE/review-map" --slurpfile note "$FBASE/review-note-map" --arg label "$E7_LABEL" '
  .hooks[0] as $h | .events[0] as $e | .mail[0] as $n |
  $map[0].projects[$h.project_id] as $p |
  $e.request_data.object_attributes as $a |
  select(.other==0 and (.hooks|length)==1 and (.events|length)==1 and (.mail|length)==1
    and $h.url=="http://127.0.0.1:39623/issue" and $h.issues_events and $h.enable_ssl_verification
    and ([$h.secret,$h.job_events,$h.pipeline_events,$h.deployment_events,$h.confidential_issues_events] | all(.==false))
    and $h.extra_events==[] and $h.name==null and $h.description==null and $h.push_events_branch_filter==null
    and $p.kind==($label+"-git") and $e.url==$h.url and $e.trigger=="issue_hooks" and $e.hook_id==$h.id
    and $e.response_status=="200" and $e.response_body=="OK" and ($e.request_headers["Idempotency-Key"]|length)>0
    and $a.title==($label+"-delivery") and $a.project_id==$p.api_id and $e.request_data.project.id==$p.api_id
    and $n.event=="new_note" and $n.sent_at==null and $n.project_id==$h.project_id
    and $n.review_iid==$review[0].iid and $review[0].project_id==$p.id and $n.review_note_id==$note[0].source
    and (.tasks|all(.kind=="measure" and .generation>0 and (.job_id|length)>0 and .due_at!=null))
    and ([.tasks[].project_id]|unique|length)==(.tasks|length)) |
  {project:$p.id, hook:$h.id, event:$e, issue:($issues[0][]|select(.source==$a.id and .iid==$a.iid and .project_id==$p.id).target),
   mail:($n+{target_note:$note[0].target,target_mr:$review[0].target,recipient:$map[0].users[$n.username],sender:$map[0].users[$n.author]}),
   repositories:([$map[0].projects[]|select(.kind!=($label+"-ui"))|.id]|sort),
   tasks:[.tasks[]|.+{target:$map[0].projects[.project_id].id}]} |
  select((.repositories|unique|length)==3) |
  .repositories as $ids | select((([.tasks[].target] - $ids)|length)==0 and
    ([.project,.issue,.mail.target_note,.mail.target_mr,.mail.recipient,.mail.sender,$ids[]] | all(type=="number" and .>0)))' \
   "$FBASE/queue-source.json" > "$FBASE/queue-plan"
plan=$FBASE/queue-plan
project=$(jq -er .project "$plan")
api owner GET "projects/$project/hooks" > "$FBASE/hooks"
if [[ $1 == import && $(jq length "$FBASE/hooks") == 0 ]]; then
    api owner POST "projects/$project/hooks" --json \
        '{"url":"http://127.0.0.1:39623/issue","issues_events":true,"push_events":false}' >/dev/null
    api owner GET "projects/$project/hooks" > "$FBASE/hooks"
fi
hook=$(jq -er 'select(length==1)|.[0]|select(.issues_events and .push_events==false and
   .enable_ssl_verification and .url=="http://127.0.0.1:39623/issue")|.id' "$FBASE/hooks")
[[ $hook =~ ^[1-9][0-9]*$ ]]
if [[ $1 == import && ! -e $FBASE/queue-receipt ]]; then
    # Rails performs its own URL hashing, header serialization and partition selection.
    {
        printf 'data = JSON.parse(Base64.strict_decode64("%s"))\nhook = WebHook.find(%s)\n' "$(base64 -w0 "$plan")" "$hook"
        cat <<'RUBY'
event = data.fetch("event")
project = data.fetch("project")
raise unless hook.project_id == project && hook.url == event.fetch("url")
raise unless Issue.find_by!(id: data.fetch("issue"), project_id: project).title == event.dig("request_data","object_attributes","title")
mail = data.fetch("mail")
Note.find_by!(id: mail.fetch("target_note"), project_id: project, noteable_type: "MergeRequest",
  noteable_id: mail.fetch("target_mr"), author_id: mail.fetch("sender"))
User.find_by!(id: mail.fetch("recipient"), username: mail.fetch("username"))
data.fetch("repositories").each do |id|
  stats = Project.find(id).statistics
  stats.refresh!(only: [:repository_size, :commit_count])
  raise unless stats.reload.repository_size.positive? && stats.commit_count.positive?
end
hook.with_lock do
  logs = WebHookLog.where(web_hook_id: hook.id)
  if logs.empty?
    WebHookLog.create!(event.except("hook_id","id").merge(
      web_hook: hook, project_id: project, interpolated_url: hook.interpolated_url, updated_at: event.fetch("created_at")))
  end
  raise unless logs.one? && logs.first.idempotency_key == event.dig("request_headers","Idempotency-Key")
end
RUBY
    } | docker exec -i "$CE_REVERSE_CONTAINER" gitlab-rails runner - >&2
    jq --argjson hook "$hook" '.+{target_hook:$hook,mail_status:"held"}' "$plan" > "$FBASE/queue-receipt.tmp"
    mv "$FBASE/queue-receipt.tmp" "$FBASE/queue-receipt"
fi
jq --argjson hook "$hook" '.+{target_hook:$hook,mail_status:"held"}' "$plan" | cmp - "$FBASE/queue-receipt"
api owner GET "projects/$project/hooks/$hook/events" > "$FBASE/queue-events"
jq -e --slurpfile plan "$plan" '
  $plan[0].event as $e | length==1 and (.[0] | .response_status==$e.response_status and
    .request_data==$e.request_data and .response_body==$e.response_body and
    .request_headers["Idempotency-Key"]==$e.request_headers["Idempotency-Key"])' "$FBASE/queue-events" >/dev/null
for id in $(jq -r '.repositories[]' "$plan"); do
    [[ $(target_sql -c "select count(*) from project_statistics where project_id=$id and repository_size>0 and commit_count>0") == 1 ]]
done
jq '{hooks:1,acknowledged:1,measured:(.repositories|length),mail_held:1}' "$plan"
