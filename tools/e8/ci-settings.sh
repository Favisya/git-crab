#!/usr/bin/env bash
# Exercise disposable project or group settings without running a pipeline.
set -euo pipefail
umask 077
source tools/e8/exchange.sh
[[ $E7_LABEL =~ ^e7[0-9a-f]{8}$ && $E7_BASE =~ ^https://127\.0\.0\.1:1844[67]$ ]]
round=A suffix=
if [[ ${E8_REPLAY:-0} == 1 ]]; then round=B suffix=-b; fi
kind=$1
response=$E7_ROOT/response
witness=$E7_ROOT/statuses
detail=$E7_ROOT/detail.json
scope=$(<"$E7_ROOT/git/id")
[[ $scope =~ ^[1-9][0-9]*$ ]]
path=$E7_LABEL-git
case "$kind" in
    ci_project_variables|ci_project_triggers) ;;
    ci_group_variables)
        [[ $2 =~ ^[1-9][0-9]*$ ]]
        scope=groups/$2
        path=$E7_LABEL-team$suffix
        witness=$E7_ROOT/group-variables.statuses
        detail=$E7_ROOT/group-variables.json
        : > "$witness"
        : > "$detail" ;;
    *) exit 2 ;;
esac
# The trigger token is visible only to the owner. Never put it or its digest
# in a command argument, log, evidence file or error message.
trap ': > "$response"' EXIT
e8_api 200 owner GET "$scope"
jq -e --arg path "$path" '.path==$path and .visibility=="private"' "$response" >/dev/null

key=E8_CHECK_$round
if [[ $kind == ci_project_triggers ]]; then
    collection=$scope/triggers
    new='{"description":"Original"}'
    update='{"description":"Edited"}'
else
    collection=$scope/variables
    new=$(jq -nc --arg key "$key" '{key:$key,value:"Original",raw:false,protected:false,masked:false}')
    update='{"value":"Edited","raw":true,"protected":true}'
fi

# Reject a response which leaks private data even if it carries HTTP 404.
denied() {
    e8_api 404 outsider "$@"
    jq -e 'keys==["message"] and (.message|test("^(404 )?(project |group )?not found$";"i"))' "$response" >/dev/null
}

empty_collection() {
    e8_api 200 owner GET "$collection"
    jq -e '.==[]' "$response" >/dev/null
}

token_fingerprint() {
    jq -jer '.token | select(type=="string" and length>16)' "$response" | sha256sum
}

# Compare the whole entity locally to catch side effects such as rotating
# the token on PUT, changing the owner, touching a timestamp or adding a row.
entity() {
    local value=$1
    if [[ $kind == ci_project_triggers ]]; then
        jq -e --argjson id "$id" --arg text "$value" --slurpfile c "$E7_CREDS" '
            .id==$id and .owner.id==($c[0].owner.id|tonumber) and .owner.username==$c[0].owner.username
            and .description==$text and has("last_used") and .last_used==null
            and (.created_at|type=="string") and (.updated_at|type=="string")
        ' "$response" >/dev/null
        [[ $(token_fingerprint) == "$fingerprint" ]]
    else
        jq -e --arg key "$key" --arg text "$value" '
            .key==$key and .value==$text and .variable_type=="env_var" and .environment_scope=="*"
            and .protected==($text=="Edited") and .raw==($text=="Edited")
            and .masked==false and .hidden==false
        ' "$response" >/dev/null
    fi
    entity_hash=$(jq -cS . "$response" | sha256sum)
}

unchanged() {
    local actual
    e8_api 200 owner GET "$item"
    actual=$(jq -cS . "$response" | sha256sum)
    [[ $actual == "$entity_hash" ]]
    e8_api 200 owner GET "$collection"
    actual=$(jq -ecS 'select(length==1) | .[0]' "$response" | sha256sum)
    [[ $actual == "$entity_hash" ]]
}

empty_collection
denied GET "$collection"
denied POST "$collection" --json "$new"
empty_collection
e8_api 201 owner POST "$collection" --json "$new"
if [[ $kind == ci_project_triggers ]]; then
    id=$(jq -er .id "$response")
    [[ $id =~ ^[1-9][0-9]*$ ]]
    item=$collection/$id
    fingerprint=$(token_fingerprint)
else
    item=$collection/$key
fi
entity Original
unchanged
denied GET "$item"
denied PUT "$item" --json "$update"
unchanged
denied DELETE "$item"
unchanged
e8_api 200 owner PUT "$item" --json "$update"
entity Edited
unchanged
e8_api 204 owner DELETE "$item"
e8_api 404 owner GET "$item"
empty_collection
jq -n --arg kind "$kind" --arg round "$round" '
    {kind:$kind,round:$round,deniedUnchanged:true,updated:true,deleted:true} +
    if $kind=="ci_project_triggers" then {tokenUnchanged:true} else {} end' > "$detail"
