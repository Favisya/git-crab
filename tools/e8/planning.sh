#!/usr/bin/env bash
# Exercise temporary planning items before the private group is scheduled for deletion.
set -euo pipefail
source tools/e8/exchange.sh
kind=$1
scope=$2
response=$E7_ROOT/response
round=A
if [[ ${E8_REPLAY:-0} == 1 ]]; then round=B; fi
name=E8-planning-$round
[[ $E7_LABEL =~ ^e7[0-9a-f]{8}$ && $scope =~ ^[1-9][0-9]*$ ]]
case "$kind" in
    project_milestones)
        [[ $scope == "$(<"$E7_ROOT/git/id")" ]]
        parent=$scope reader=reporter
        witness=$E7_ROOT/statuses detail=$E7_ROOT/detail.json ;;
    group_labels|group_milestones)
        parent=groups/$scope reader=owner
        witness=$E7_ROOT/$kind.statuses detail=$E7_ROOT/$kind.json ;;
    *) exit 2 ;;
esac
collection=$parent/${kind#*_}

milestone() {
    jq -e --argjson id "$id" --argjson iid "$iid" --arg title "$1" --arg state "$2" '
        .id==$id and .iid==$iid and .title==$title and .state==$state and
        .description=="Planning cycle" and .start_date=="2030-03-01" and .due_date=="2030-03-31"
    ' "$response"
}

label() {
    jq -e --argjson id "$id" --arg name "$1" --arg color "$2" '
        .id==$id and .name==$name and .color==$color and .description=="Planning cycle"
    ' "$response"
}

if [[ $kind == group_labels ]]; then
    payload=$(jq -nc --arg name "$name" '{name:$name,color:"#123456",description:"Planning cycle"}')
    edit=$(jq -nc --arg name "$name-edited" '{new_name:$name,color:"#654321"}')
else
    payload=$(jq -nc --arg name "$name" '{title:$name,description:"Planning cycle",
        start_date:"2030-03-01",due_date:"2030-03-31"}')
    edit=$(jq -nc --arg name "$name-edited" '{title:$name,state_event:"close"}')
fi
e8_api 200 "$reader" GET "$collection"
jq -e '.==[]' "$response"
e8_api 404 outsider POST "$collection" --json "$payload"
e8_api 200 "$reader" GET "$collection"
jq -e '.==[]' "$response"
e8_api 201 owner POST "$collection" --json "$payload"
id=$(jq -er '.id|select(type=="number" and .>0)' "$response")
item=$collection/$id
if [[ $kind == group_labels ]]; then
    label "$name" '#123456'
else
    iid=$(jq -er '.iid|select(type=="number" and .>0)' "$response")
    milestone "$name" active
fi
e8_api 404 outsider GET "$item"
e8_api 404 outsider PUT "$item" --json "$edit"
e8_api 404 outsider DELETE "$item"
e8_api 200 "$reader" GET "$item"
if [[ $kind == group_labels ]]; then
    label "$name" '#123456'
    e8_api 200 owner PUT "$collection/$name" --json "$edit"
    label "$name-edited" '#654321'
    e8_api 404 owner GET "$collection/$name"
    e8_api 200 owner GET "$collection/$name-edited"
    label "$name-edited" '#654321'
else
    milestone "$name" active
    e8_api 200 owner PUT "$item" --json "$edit"
    milestone "$name-edited" closed
    e8_api 200 "$reader" GET "$item"
    milestone "$name-edited" closed
    e8_api 200 owner PUT "$item" --json '{"state_event":"activate"}'
    milestone "$name-edited" active
    e8_api 200 "$reader" GET "$item"
    milestone "$name-edited" active
fi
# Query the checked REST record before other requests overwrite the response.
# Leave the temporary collection empty even if a GraphQL assertion fails.
queries=$(NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/planning-queries.cjs "$kind" "$scope") || queries=
if [[ $kind == project_milestones ]]; then
    for relation in issues merge_requests; do
        e8_api 404 outsider GET "$item/$relation"
        e8_api 200 reporter GET "$item/$relation"
        jq -e '.==[]' "$response"
    done
fi
e8_api 204 owner DELETE "$item"
e8_api 404 "$reader" GET "$item"
e8_api 200 "$reader" GET "$collection"
jq -e '.==[]' "$response"
[[ -n $queries ]]
jq -nc --arg kind "$kind" --arg edited "$name-edited" --argjson queries "$queries" '
    {kind:$kind,edited:$edited,deniedUnchanged:true,remaining:0,queries:$queries}
' > "$detail"
