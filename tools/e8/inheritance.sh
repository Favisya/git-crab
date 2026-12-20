# shellcheck shell=bash
# Sourced in a subshell inside project.sh's fresh private group.
[[ $E7_LABEL =~ ^e7[0-9a-f]{8}$ && $name == "$E7_LABEL-team$suffix" && $id =~ ^[1-9][0-9]*$ ]]
parent=groups/$id
path=$name/grants
uid=$(jq -er '.outsider.id | tonumber' "$E7_CREDS")
owner=$(jq -er '.owner.id | tonumber' "$E7_CREDS")
[[ $uid =~ ^[1-9][0-9]*$ && $owner =~ ^[1-9][0-9]*$ && $uid != "$owner" ]]

member_level() {
    jq -e --argjson user "$uid" --argjson level "$1" '.id==$user and .access_level==$level' "$response"
}
owner_only() {
    jq -e --argjson owner "$owner" 'length==1 and .[0].id==$owner and .[0].access_level==50' "$response"
}
child_visible() {
    jq -e --argjson child "$child" --argjson parent "$id" --arg path "$path" '
      .id==$child and .parent_id==$parent and .full_path==$path and .name=="grants" and
      .visibility=="private" and .marked_for_deletion_on==null' "$response"
}

e8_api 200 owner GET "$parent/members"
owner_only
e8_api 201 owner POST groups --json "{\"name\":\"grants\",\"path\":\"grants\",\"parent_id\":$id,\"visibility\":\"private\"}"
child=$(jq -er '.id | tonumber' "$response")
[[ $child =~ ^[1-9][0-9]*$ && $child != "$id" ]]
child_visible
group=groups/$child
e8_api 404 outsider GET "$group"
e8_api 200 owner PUT "$group" --json '{"description":"Inherited access"}'
jq -e '.description=="Inherited access"' "$response"

e8_api 201 owner POST "$parent/members" --json "{\"user_id\":$uid,\"access_level\":30}"
member_level 30
e8_api 200 owner GET "$parent/members/$uid"
member_level 30
e8_api 200 outsider GET "$parent/descendant_groups"
jq -e --argjson child "$child" --arg path "$path" 'length==1 and .[0].id==$child and .[0].full_path==$path' "$response"
e8_api 200 outsider GET "$group"
child_visible
e8_api 400 owner POST "$group/members" --json "{\"user_id\":$uid,\"access_level\":20}"
e8_api 404 owner GET "$group/members/$uid"
e8_api 200 owner GET "$group/members/all/$uid"
member_level 30

# Capture this separately while the private subgroup still exists.
if ! bash tools/e8/project-share.sh "$child"; then
    echo "Project sharing check failed on $E7_SIDE" >&2
    : > "$E7_ROOT/share.json"
fi
if ! bash tools/e8/project-transfer.sh "$child"; then
    echo "Project transfer check failed on $E7_SIDE" >&2
    : > "$E7_ROOT/move.json"
fi

e8_api 200 owner PUT "$parent/members/$uid" --json '{"access_level":20}'
member_level 20
e8_api 200 outsider GET "$group"
child_visible
e8_api 403 outsider PUT "$group" --json '{"description":"Denied"}'
e8_api 200 owner GET "$group"
child_visible
jq -e '.description=="Inherited access"' "$response"
e8_api 200 owner GET "$group/members/all"
jq -e --argjson uid "$uid" 'map(select(.id==$uid)) | length==1 and .[0].access_level==20' "$response"

e8_api 204 owner DELETE "$parent/members/$uid"
e8_api 404 owner GET "$parent/members/$uid"
e8_api 404 owner GET "$group/members/all/$uid"
e8_api 404 outsider GET "$parent"
e8_api 404 outsider GET "$group"

# Return to the one-group checkpoint shape. Only purge our own empty child.
e8_api 200 owner GET "$group/members/all"
owner_only
for resource in projects subgroups; do
    e8_api 200 owner GET "$group/$resource"
    jq -e '.==[]' "$response"
done
e8_api 200 owner GET "$group"
child_visible
e8_api 202 owner DELETE "$group"
e8_api 200 owner GET "$group"
marked=$(jq -er --argjson child "$child" --argjson parent "$id" --arg path "$path" '
    select(.id==$child and .parent_id==$parent and .marked_for_deletion_on!=null and .visibility=="private" and
           .full_path==($path+"-deletion_scheduled-"+($child|tostring))) | .full_path | @uri' "$response")
e8_api 202 owner DELETE "$group?permanently_remove=true&full_path=$marked"
for _ in {1..60}; do
    : > "$E7_ROOT/poll"
    if ! witness="$E7_ROOT/poll" e8_api 200 owner GET "$group" 2>/dev/null; then
        [[ $(<"$E7_ROOT/poll") == 404 ]]
        break
    fi
    sleep 0.25
done
e8_api 404 owner GET "$group"
e8_api 404 owner GET "groups/$name%2Fgrants"
e8_api 200 owner GET "$parent/subgroups"
jq -e '.==[]' "$response"
e8_api 200 owner GET "$parent/members/all"
owner_only
