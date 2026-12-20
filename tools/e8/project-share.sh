#!/usr/bin/env bash
# The outsider inherits Developer from the private parent of this temporary group.
set -euo pipefail
umask 077
source tools/e8/exchange.sh
child=$1
project=$(<"$E7_ROOT/git/id")
[[ $E7_LABEL =~ ^e7[0-9a-f]{8}$ && $child =~ ^[1-9][0-9]*$ && $project =~ ^[1-9][0-9]*$ ]]
round=A suffix=
if [[ ${E8_REPLAY:-0} == 1 ]]; then round=B suffix=-b; fi
path=$E7_LABEL-team$suffix/grants
response=$E7_ROOT/response
witness=$E7_ROOT/share.statuses
branch=$project/repository/branches/feature-01
shared=groups/$child/projects/shared
grant=$project/share
revoke=$grant/$child
payload=$(jq -nc --argjson g "$child" '{group_id:$g,group_access:20}')

check_link() {
    e8_api 200 owner GET "$project"
    jq -e --argjson group "$child" --arg path "$path" '
        .shared_with_groups | length==1 and .[0].group_id==$group and
         .[0].group_full_path==$path and .[0].group_access_level==20' "$response"
}
e8_api 200 owner GET "$project"
jq -e --arg path "$E7_LABEL-git" '
    .path==$path and .visibility=="private" and .shared_with_groups==[]' "$response"
e8_api 200 outsider GET "groups/$child"
jq -e --arg path "$path" '.full_path==$path and .visibility=="private"' "$response"
e8_api 200 outsider GET "$shared"
jq -e '.==[]' "$response"
e8_api 404 outsider GET "$branch"
e8_api 404 outsider POST "$grant" --json "$payload"
e8_api 404 outsider GET "$branch"
e8_api 201 owner POST "$grant" --json "$payload"
trap 'witness= e8_api 204 owner DELETE "$revoke" || true' EXIT
jq -e --argjson project "$project" --argjson group "$child" '
    .id>0 and .group_id==$group and .project_id==$project and .group_access==20 and .expires_at==null' "$response"
e8_api 409 owner POST "$grant" --json "$payload"
check_link
e8_api 200 outsider GET "$shared"
jq -e --argjson id "$project" 'length==1 and .[0].id==$id' "$response"
e8_api 200 outsider GET "groups/$child/projects?with_shared=false"
jq -e '.==[]' "$response"
e8_api 200 outsider GET "$branch"
jq -e --arg head "$(git -C "$E7_ROOT/git/repo" rev-parse feature-01)" '
    .name=="feature-01" and .commit.id==$head and .can_push==false' "$response"
e8_api 403 outsider DELETE "$revoke"
check_link
trap - EXIT
e8_api 204 owner DELETE "$revoke"
e8_api 404 owner DELETE "$revoke"
e8_api 200 owner GET "$project"
jq -e '.shared_with_groups==[]' "$response"
e8_api 200 outsider GET "$shared"
jq -e '.==[]' "$response"
e8_api 404 outsider GET "$branch"
jq -nc --arg round "$round" '{round:$round,groupLevel:30,cap:20,canPush:false,
    duplicateRejected:true,deniedUnchanged:true,revoked:true}' > "$E7_ROOT/share.json"
