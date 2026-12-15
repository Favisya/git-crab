#!/usr/bin/env bash
source "$(dirname "$0")/env.sh"
base=$(cd "$(dirname "$0")" && pwd)
cd "$FBASE"
source_sql -c "SELECT json_build_object('id',i.id,'iid',i.iid,'uuid',i.project_id,'author',i.author,
    'title',i.title,'description',CASE WHEN i.description_is_null THEN NULL ELSE i.description END,
    'created_at',i.created_at,'last_iid',c.last_iid,'version',i.state_version,
    'subscribed',(SELECT subscribed FROM thread_subscriptions WHERE username=i.author AND project_id=i.project_id AND issue_iid=i.iid))
    FROM issues i JOIN issue_counters c ON c.project_id=i.project_id
    WHERE NOT i.is_closed AND NOT i.confidential AND i.milestone_id IS NULL ORDER BY i.id" > issues
[[ $(source_sql -c 'SELECT count(*) FROM issues') == 3 && $(wc -l <issues) == 3 ]]
jq -se --arg label "$E7_LABEL" 'map(select(.title==($label+"-forge")))|length==1' issues >/dev/null
while IFS= read -r source; do
    project=$(project_id "$(jq -er .uuid <<<"$source")")
    role=$(role_of "$(jq -er .author <<<"$source")")
    iid=$(jq -er .iid <<<"$source")
    file="$project.$iid.issue"
    if ! api owner GET "projects/$project/issues" |jq -e --argjson iid "$iid" 'any(.[];.iid==$iid)' >/dev/null; then
        jq '{title,description,iid}' <<<"$source" |api "$role" POST "projects/$project/issues" --json @- > /dev/null
    fi
    if jq -e '.subscribed==false' <<<"$source" >/dev/null; then
        if api "$role" GET "projects/$project/issues/$iid" | jq -e '.subscribed' >/dev/null; then
            api "$role" POST "projects/$project/issues/$iid/unsubscribe" >/dev/null
        fi
    fi
    api "$role" GET "projects/$project/issues/$iid" | jq -ce --argjson row "$source" \
      'select(.iid==$row.iid and .title==$row.title and .state=="opened" and .author.username==$row.author
          and .imported==false and .imported_from=="none"
          and (.description//"")==($row.description//"") and ($row.subscribed==null or .subscribed==$row.subscribed))
        | {source:$row.id,target:.id,iid,project_id,created_at:$row.created_at,last_iid:$row.last_iid}' > "$file"
done < issues
jq -s . ./*.issue > issue-map
events=$(source_sql -c 'SELECT json_agg(json_build_object(
    $$issue_id$$,issue_id,$$author$$,author,$$state$$,state,$$created_at$$,created_at) ORDER BY id)
    FROM issue_state_events')
[[ $(jq length <<<"$events") == 44 ]]
target_sql -v issues="$(<issue-map)" -v events="$events" < "$base/events.sql"
ui=$(jq -er .id ui.project)
api owner GET "projects/$ui/issues/1/resource_state_events?per_page=100" |
    jq -e --argjson source "$events" 'sort_by(.id)| map([.state,.user.username])==($source|map([.state,.author]))' >/dev/null
