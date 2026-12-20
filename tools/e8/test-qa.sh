#!/usr/bin/env bash
# Exercise the evidence and deletion guards on synthetic JSON without a server.
set -euo pipefail
coverage=tools/e8/coverage.json
jq -e --slurpfile catalog tests/fixtures/ce-19.6.2/ce-19.6.2-contract-ids.json '
    (.qa|length)==12 and ((.qa|keys)-$catalog[0].qa)==[]' "$coverage" >/dev/null
before='[{"id":4,"path_with_namespace":"owner/retained","marked_for_deletion_on":null}]'
after=$(jq -nc --argjson before "$before" '$before + [
    {id:6,path_with_namespace:"owner/api-basics-1111111111111111-deletion_scheduled-6",marked_for_deletion_on:"2026-12-15"},
    {id:7,path_with_namespace:"owner/api-basics-2222222222222222-deletion_scheduled-7",marked_for_deletion_on:"2026-12-15"}]')
starts=$(jq -c '.qa|keys|map({id:.,full_description:("case "+.)} +
    (if endswith("/files_spec.rb[1:1:1]") then {project:"api-basics-1111111111111111"}
     elif endswith("/files_spec.rb[1:1:2:1]") then {project:"api-basics-2222222222222222"}
     else {} end))' "$coverage")
delta() {
    jq -ce --arg user owner --argjson before "[$before]" --argjson starts "$starts" \
        --slurpfile coverage "$coverage" -f tools/e8/qa-projects.jq
}
removed=$(delta <<<"$after")
jq -e 'map(.id)==[6,7] and all(.[];.marked)' <<<"$removed" >/dev/null
for fault in 'del(.[0])' '.[1].id=4' '.[1].path_with_namespace|=sub("owner";"other")' \
    '.[1].path_with_namespace|=sub("1111";"9999")' '.[1].path_with_namespace+="0"'; do
    if jq "$fault" <<<"$after" | delta >/dev/null 2>&1; then
        echo "Unsafe QA deletion accepted for $fault" >&2
        exit 1
    fi
done

log=$(jq -r '.[] | "Starting test: "+.full_description' <<<"$starts")
created=$(jq -c '[.qa[].snippet | select(.!=null)]' "$coverage")
result=$(jq -c '{examples:map({id,full_description,status:"passed"}),summary:{
    example_count:length,errors_outside_of_examples_count:0,failure_count:0,pending_count:0}}' <<<"$starts")
check() {
    jq -sce --arg mode upstream_qa --argjson starts "$starts" --argjson created "$created" --argjson projects "[$removed]" \
        --argjson rc "$1" --arg log "$log" --slurpfile coverage "$coverage" -f tools/e8/qa-result.jq
}
check 0 <<<"$result" | jq -e 'length==12 and all(.[];.started and .status=="passed" and .mode=="upstream_qa")' >/dev/null
if starts='[]' check 0 <<<"$result" >/dev/null; then exit 1; fi
if log='' check 0 <<<"$result" >/dev/null; then exit 1; fi
if jq '.examples[0].id=.examples[1].id' <<<"$result" | check 0 >/dev/null; then exit 1; fi
if jq '.examples |= (.[0].id as $id | .[0].id=.[1].id | .[1].id=$id)' <<<"$result" | check 0 >/dev/null; then exit 1; fi
jq '.examples[0].status="pending" | .summary.pending_count=1' <<<"$result" | check 0 |
    jq -e '[.[] | select(.status=="pending")] | length==1' >/dev/null

# A crash before the example's DELETE still requires cleanup. Do not give
# credit if the client claims success but the project was not marked.
removed=$(jq '.[1].marked_for_deletion_on=null | .[1].path_with_namespace|=split("-deletion")[0]' <<<"$after" | delta)
if check 0 <<<"$result" >/dev/null; then exit 1; fi
jq '(.examples[] | select(.id|endswith("/files_spec.rb[1:1:1]"))).status="failed" |
    .summary.failure_count=1' <<<"$result" | check 1 |
    jq -e '[.[] | select(.status=="failed")] | length==1' >/dev/null

# Simulate the last ID lookup, including a path change between list and GET.
source tools/e8/exchange.sh
E7_ROOT=$(mktemp -d)
trap 'rm -f -- "$E7_ROOT/response" "$E7_ROOT/poll"; rmdir "$E7_ROOT"' EXIT
deleted=
e8_api() {
    if [[ $3 == DELETE ]]; then deleted=$4; return; fi
    if [[ -n ${witness:-} ]]; then echo 404 > "$witness"; return 1; fi
    [[ $2 == owner && $3 == GET && $4 == 6 ]]
}
path=owner/api-basics-1111111111111111
jq '.[1]+{visibility:"private"}' <<<"$after" > "$E7_ROOT/response"
if e8_purge_marked_project 6 "$path-other"; then exit 1; fi
[[ -z $deleted ]]
e8_purge_marked_project 6 "$path"
[[ $deleted == '6?permanently_remove=true&full_path=owner%2Fapi-basics-1111111111111111-deletion_scheduled-6' ]]
