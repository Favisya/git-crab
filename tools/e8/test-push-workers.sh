#!/usr/bin/env bash
# A delayed second branch once created pipeline 1 ahead of the imported history.
set -euo pipefail
refs=$'abc\trefs/heads/e8-proof-a\ndef\trefs/heads/main\n'
created=2026-04-05T02:00:00.000Z
main=$(jq -cn --arg now "$created" '{
    class:"CreatePipelineWorker",job_status:"done",created_at:$now,correlation_id:"new",
    "meta.caller_id":"Repositories::PostReceiveWorker","meta.project":"owner/ci",
    args:[1,2,"refs/heads/main","push"]
}')
branch=$(jq -c '.args[2]="refs/heads/e8-proof-a"' <<<"$main")
check() {
    local limit=$1 expected=$2
    shift 2
    result=$(printf '%s\n' "$@" | jq -Rn --arg refs "$refs" --arg created "$created" \
        --arg project owner/ci --argjson limit "$limit" -f tools/e8/reverse/push-workers.jq)
    [[ $result == "$expected" ]]
}
check 4 true "$main" "$branch"
check 0 true "$branch" "$main"
check 1 true "$branch"
check 0 false "$main"
check 4 false "$main" "$main"
check 4 false "$branch" "$main" "$branch"
for edit in '.job_status="start"' '.created_at="2026-04-05T01:59:59.999Z"' \
    '."meta.project"="owner/other"' '.args[3]="web"' '.correlation_id="other"'; do
    check 4 false "$main" "$(jq -c "$edit" <<<"$branch")"
done
check 4 true "$main" "$branch" "$(jq -c '.created_at="2026-04-05T01:59:59.999Z"' <<<"$branch")"
