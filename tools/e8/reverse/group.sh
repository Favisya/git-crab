#!/usr/bin/env bash
source "$(dirname "$0")/env.sh"
cd "$FBASE"
group=$(source_sql -c "SELECT json_build_object('id',n.id,'name',n.deletion_original_name,'path',n.deletion_original_path,
   'owner',n.deletion_marked_by,'visibility',n.visibility,'full_path',n.full_path,'source_time',n.deletion_marked_at,
   'marked_on',(n.deletion_marked_at AT TIME ZONE 'UTC')::date,'days',forge_deletion_days())
   FROM namespaces n JOIN group_members g ON g.namespace_id=n.id AND g.username=n.deletion_marked_by
   WHERE n.kind='group' AND n.parent_id IS NULL AND n.visibility='private' AND n.deletion_marked_at IS NOT NULL
   AND NOT n.purge_requested AND g.access_level=50 AND g.expires_at IS NULL AND n.deletion_marked_at<=now()
   AND (n.deletion_marked_at AT TIME ZONE 'UTC')::date+forge_deletion_days()>(now() AT TIME ZONE 'UTC')::date")
jq -e --arg label "$E7_LABEL" --slurpfile c "$CE_REVERSE_CREDS" \
   '.path==($label+"-team") and .owner==$c[0].owner.username and .name==.path
    and .full_path==(.path+"-deletion_scheduled-"+(.id|tostring))' <<<"$group" >/dev/null
if [[ ! -s group.created ]]; then
    jq '{name,path,visibility}' <<<"$group" |api owner POST groups --json @- |jq -er .id > group.created
fi
id=$(<group.created)
[[ $id =~ ^[1-9][0-9]*$ ]]
if api owner GET "groups/$id" |jq -e --argjson row "$group" \
        '.full_path==$row.path and .visibility==$row.visibility and .marked_for_deletion_on==null' >/dev/null; then
    # Schedule deletion of this newly converted group. Never request immediate removal.
    api owner DELETE "groups/$id" >/dev/null
fi
# The conversion can cross midnight UTC. Preserve the source clock in both
# CE schedule representations, only on the already pending synthetic group.
target_sql -v group="$group" -v id="$id" <<'SQL'
BEGIN;
SET LOCAL TIME ZONE 'UTC';
SELECT n.id AS pending_id, g.source_time AS marked_at
FROM jsonb_to_record(:'group'::jsonb) AS g(path text, owner text, source_time timestamptz, days int)
JOIN namespaces n ON n.id=:'id' AND n.path=g.path||'-deletion_scheduled-'||n.id
JOIN namespace_details d ON d.namespace_id=n.id
JOIN group_deletion_schedules s ON s.group_id=n.id AND s.user_id=d.creator_id
JOIN users u ON u.id=s.user_id AND u.username=g.owner
JOIN members m ON m.source_type='Namespace' AND m.source_id=n.id AND m.user_id=u.id
WHERE n.type='Group' AND n.parent_id IS NULL AND n.visibility_level=0 AND n.state=2 AND n.path=n.name
  AND m.access_level=50 AND m.state=0 AND m.expires_at IS NULL
  AND d.deletion_scheduled_at::date=s.marked_for_deletion_on
  AND g.days=(SELECT deletion_adjourned_period FROM application_settings)
  AND g.source_time::date+g.days>CURRENT_DATE AND g.source_time<=now()
  AND NOT EXISTS (SELECT FROM members WHERE source_type='Namespace' AND source_id=n.id AND id<>m.id)
  AND NOT EXISTS (SELECT FROM namespaces WHERE parent_id=n.id)
  AND NOT EXISTS (SELECT FROM projects WHERE namespace_id=n.id)
FOR UPDATE OF n,d,s,m \gset
UPDATE group_deletion_schedules SET marked_for_deletion_on=:'marked_at'::timestamptz::date
WHERE group_id=:'pending_id';
UPDATE namespace_details SET deletion_scheduled_at=:'marked_at' WHERE namespace_id=:'pending_id';
COMMIT;
SQL
api owner GET "groups/$id" |jq -ce --argjson row "$group" \
   'select(.visibility==$row.visibility and .marked_for_deletion_on==$row.marked_on and
      .full_path==($row.path+"-deletion_scheduled-"+(.id|tostring))) |
      {source:$row.id,source_path:$row.full_path,target:.id,target_path:.full_path,marked_on:$row.marked_on}' >group.map
api owner GET "groups/$id/members/all" |jq -e --argjson row "$group" \
   'length==1 and .[0].username==$row.owner and .[0].access_level==50' >/dev/null
