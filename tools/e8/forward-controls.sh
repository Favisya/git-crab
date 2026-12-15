# shellcheck shell=bash
# Separate, newly prepared target. Only this copy may be changed by the controls.
[[ $1 == controls && $PGPORT == 18539 && $FORGE_LISTEN == 127.0.0.1:18537 ]]
mv "$work/prepared" "$work/control-only"
start_db
registry_id=$(jq -er .projects.registry "$manifest")
uuid=$(target_db -c "SELECT id FROM projects WHERE api_id=$registry_id")
read -r oid size < "$work/lfs"
[[ $oid =~ ^[0-9a-f]{64}$ && $size == 65536 && $uuid =~ ^[a-f0-9-]{36}$ ]]
object=$FORGE_REPOS/$uuid.git/forge-lfs/${oid:0:2}/${oid:2}
mv "$object" "$work/held"
if "$FORGE_BIN" check-lfs "${registry[@]}" > "$work/missing.log" 2>&1; then
    echo 'Missing object accepted' >&2
    exit 1
fi
mv "$work/held" "$object"
"$FORGE_BIN" check-lfs "${registry[@]}" >&2

# A rolled-back grant loss must disagree with the original effective permissions.
target_db -F $'\t' -v project="$git_id" <<'SQL' > "$work/restricted"
BEGIN;
DELETE FROM members m USING projects p WHERE m.project_id=p.id AND p.api_id=:'project' AND m.role='writer';
SELECT api_id,actor,greatest(direct_level,group_level) FROM project_membership ORDER BY api_id,actor COLLATE "C";
ROLLBACK;
SQL
[[ $(wc -l < "$work/restricted") == 7 ]]
if cmp -s "$source/grants" "$work/restricted"; then exit 1; fi

start_server
api owner "projects/$registry_id" 200 -X PUT --json '{"lfs_enabled":false}'
jq -e '.lfs_enabled==false' "$work/response" >/dev/null
api owner "projects/$ui_id/issues" 201 --json '{"title":"Write after migration"}'
iid=$(jq -er --slurpfile m "$manifest" '.iid|select(.>$m[0].marker.deleted)' "$work/response")
stop_server
stop_db
start_db
start_server
api owner "projects/$ui_id/issues/$iid" 200
jq -e '.title=="Write after migration"' "$work/response" >/dev/null
api developer "projects/$git_id" 200
api outsider "projects/$git_id" 404
api owner "projects/$registry_id" 200
jq -e '.lfs_enabled==false' "$work/response" >/dev/null
media=application/vnd.git-lfs+json
status=$(jq -er '.owner|"Authorization: Basic "+((.username+":"+.token)|@base64)' "$work/credentials.json" |
    curl -qsS --max-time 10 --noproxy '*' -H @- -H "Content-Type: $media" -H "Accept: $media" \
        -d "{\"operation\":\"download\",\"objects\":[{\"oid\":\"$oid\",\"size\":$size}]}" \
        -o "$work/lfs-denied" -w '%{http_code}' "$E8_URL/$owner/$E7_LABEL-registry.git/info/lfs/objects/batch")
[[ $status == 404 ]]
[[ $(target_db -c "SELECT count(*) FROM project_webhook_events") == 1 ]]
stop_server
stop_db
jq -n --argjson iid "$iid" '{lost_object_rejected:true,missing_grant_detected:true,
    inherited_event_count:1,revoked_status:404,disabled_lfs:404,next_issue:$iid}'
