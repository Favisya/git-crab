#!/usr/bin/env bash
# Only move a fresh empty private project. Never move or purge the four
# persisted repositories. The invited developer is inherited from the parent.
set -euo pipefail
umask 077
source tools/e8/exchange.sh
child=$1
[[ $E7_LABEL =~ ^e7[a-f0-9]{8}$ && $child =~ ^[1-9][0-9]*$ ]]
round=A suffix=
if [[ ${E8_REPLAY:-0} == 1 ]];then round=B suffix=-b;fi
parent=$E7_LABEL-team$suffix
target=$parent/grants
owner=$(jq -er '.owner.username | select(test("^e8[a-f0-9]{12}owner$"))' "$E7_CREDS")
name=$E7_LABEL-move$suffix
src=$owner/$name
dest=$target/$name
witness=$E7_ROOT/move.statuses
response=$E7_ROOT/response
e8_api 200 owner GET "groups/$child"
jq -e --arg path "$target" '.full_path==$path and .visibility=="private"' "$response"
body=$(jq -nc --arg name "$name" '{name:$name,path:$name,visibility:"private",description:"Transfer canary",auto_devops_enabled:false}')
e8_api 201 owner POST projects --json "$body"
id=$(jq -er --arg path "$src" 'select(.path_with_namespace==$path and .visibility=="private") | .id | tonumber' "$response")
[[ $id =~ ^[1-9][0-9]*$ ]]
if [[ $round == B ]]; then
    case "$E7_SIDE" in
        ce) last=$FBASE/project-sequence ;;
        forge) last=$E8_OUTPUT/project-sequence ;;
        *) exit 1 ;;
    esac
    [[ $(<"$last") =~ ^[1-9][0-9]*$ && $id -gt $(<"$last") ]]
fi
where() {
    jq -e --arg path "$1" --argjson id "$id" '
        .id==$id and .visibility=="private" and .description=="Transfer canary" and
        .path_with_namespace==$path and .empty_repo==true' "$response"
}
where "$src"
locations=$id/transfer_locations?search=grants
move=$id/transfer
payload=$(jq -nc --arg n "$child" '{namespace:$n}')
e8_api 404 outsider GET "$locations"
e8_api 404 outsider PUT "$move" --json "$payload"
e8_api 200 owner GET "$id"
where "$src"
e8_api 200 owner GET "$locations"
jq -e --arg path "$target" --argjson child "$child" '
    any(.[]; .id==$child and .full_path==$path)' "$response"
e8_api 200 owner PUT "$move" --json "$payload"
jq -e --argjson id "$id" '.id==$id' "$response"
# Sidekiq may still be moving the project when the response arrives.
for _ in {1..90}; do
    witness= e8_api 200 owner GET "$id"
    if [[ $(jq -er .path_with_namespace "$response") == "$dest" ]];then break;fi
    where "$src"
    sleep 0.4
done
e8_api 200 owner GET "$id"
where "$dest"
e8_api 200 outsider GET "$id"
where "$dest"
e8_api 403 outsider GET "$locations"
e8_api 403 outsider PUT "$move" --json "$(jq -nc --arg n "$owner" '{namespace:$n}')"
e8_api 200 owner GET "$id"
where "$dest"
e8_api 202 owner DELETE "$id"
e8_purge_marked_project "$id" "$dest"
e8_api 404 outsider GET "$id"
for path in "$src" "$dest";do
    e8_api 404 owner GET "$(jq -nr --arg path "$path" '$path|@uri')"
done
jq -nc --arg round "$round" '{round:$round,history:["personal","group","deleted"],deniedUnchanged:true}' >"$E7_ROOT/move.json"
