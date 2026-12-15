#!/usr/bin/env bash
# Untimed companion to the exchange. Use separate copies of the E8 projects.
set -euo pipefail
umask 077
if [[ ${1:-} == compare ]]; then
    [[ $# == 5 ]]
    # Compare independently generated histories without their local IDs and
    # clocks. Across a transfer those same fields must match the source.
    jq -es '
        def contents: map(del(.id,.created_at));
        def survives($before; $after):
            ($before|length)==2 and ($after|length)==3
            and $before[0].start_commit_sha!=$before[1].start_commit_sha
            and $after[1:]==$before and $after[0].id>$after[1].id
            and ($after|map(.id)|unique|length)==3
            and ($after|map(.head_commit_sha)|unique|length)==3
            and all($after[]; .commits[0]==.head_commit_sha and .state=="collected"
                and (.diffs|length)>0 and (.patch_id_sha|length)==64);
        select(length==4 and survives(.[0];.[3]) and survives(.[1];.[2])
            and (.[0]|contents)==(.[1]|contents) and (.[2]|contents)==(.[3]|contents)) |
        {ce_to_forge:.[3]|map(.id),forge_to_ce:.[2]|map(.id),
         commits:.[2]|map(.commits|length),files:.[2]|map(.diffs|length)}' "$2" "$3" "$4" "$5"
    exit
fi
source "$(dirname "$0")/exchange.sh"
: "${E7_ROOT:?}" "${E7_CREDS:?}" "${E7_BASE:?}" "${E7_SIDE:?}" "${E7_LABEL:?}"
[[ $E7_BASE =~ ^https?://127\.0\.0\.1:[0-9]+$ && $E7_LABEL =~ ^e7[a-f0-9]{8}$ ]]
export E7_CA=${E7_CA:-/dev/null} NO_PROXY=127.0.0.1 GIT_TERMINAL_PROMPT=0
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_SSL_CAINFO=$E7_CA
export GIT_AUTHOR_NAME=Benchmark GIT_AUTHOR_EMAIL=bench@example.invalid
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
export GIT_AUTHOR_DATE='2026-02-01T00:00:00Z' GIT_COMMITTER_DATE='2026-02-01T00:00:00Z'
id=$(<"$E7_ROOT/git/id")
[[ $id =~ ^[1-9][0-9]*$ ]]
path="$(jq -er '.owner.username' "$E7_CREDS")/$E7_LABEL-git"
response=$E7_ROOT/response
e8_api 200 owner GET "$id"
jq -e --arg p "$path" '.path_with_namespace==$p and .visibility=="private"' "$response" >/dev/null
mr=$id/merge_requests/1
e8_api 200 developer GET "$mr"
review=$(jq -er 'select(.iid==1 and .state=="opened" and .source_branch=="feature-01"
    and .target_branch=="main" and .title=="Review") | .id' "$response")
work=$(mktemp -d "$E7_ROOT/history.XXXXXXXX")
url=$E7_BASE/$path.git

git_as() (
    local role=$1
    shift
    GIT_CONFIG_VALUE_0=$(jq -er --arg r "$role" '.[$r] | "Authorization: Basic " + ((.username + ":" + .token) | @base64)' "$E7_CREDS")
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader GIT_CONFIG_VALUE_0
    timeout 90 git "$@"
)

snapshot() {
    local count=$1 dest=$2 version
    e8_api 200 developer GET "$mr/versions"
    jq -ce --argjson count "$count" --argjson mr "$review" '
        select(length==$count and ([.[].id]|unique|length)==$count
            and all(.[]; .merge_request_id==$mr and .state=="collected"))' "$response" > "$work/list"
    e8_api 404 outsider GET "$mr/versions"
    : > "$work/details"
    while read -r version; do
        e8_api 200 developer GET "$mr/versions/$version"
        jq -ce --slurpfile list "$work/list" --argjson version "$version" '
            select(.id==$version and del(.commits,.diffs)==($list[0][] | select(.id==$version))
                and .commits[0].id==.head_commit_sha and (.diffs|length)>0) |
            {id,created_at:(.created_at|sub("Z$";"") | split(".") | .[0]+"."+((.[1]//"")+"000")[:3]),
             state,base_commit_sha,start_commit_sha,head_commit_sha,patch_id_sha,real_size,diffs,
             commits:[.commits[].id]}' "$response" >> "$work/details"
        e8_api 404 outsider GET "$mr/versions/$version"
    done < <(jq -r '.[].id' "$work/list")
    jq -seS --argjson count "$count" 'select(length==$count)' "$work/details" > "$dest"
}

advance() {
    local stage=$1
    git_as developer clone --quiet --no-checkout "$url" "$work/repo"
    if [[ $stage == before ]]; then
        git -C "$work/repo" switch -q main
        printf 'Target update\n' > "$work/repo/target.txt"
        git -C "$work/repo" add target.txt
        git -C "$work/repo" commit -qm 'Advance target'
        git_as owner -C "$work/repo" push --quiet origin main
    fi
    git -C "$work/repo" switch -q feature-01
    printf '%s\n' "$stage" > "$work/repo/review.txt"
    git -C "$work/repo" add review.txt
    git -C "$work/repo" commit -qm "Review $stage exchange"
    git_as developer -C "$work/repo" push --quiet origin feature-01
    head=$(git -C "$work/repo" rev-parse HEAD)
    target=$(git -C "$work/repo" rev-parse main)
    for _ in {1..120}; do
        e8_api 200 developer GET "$mr/versions"
        if jq -e --arg h "$head" --arg t "$target" '
            .[0].head_commit_sha==$h and .[0].start_commit_sha==$t and .[0].state=="collected"' "$response" >/dev/null; then
            return
        fi
        sleep 1
    done
    echo "Missing $stage exchange version" >&2
    return 1
}

case ${1:-} in
    before)
        [[ ! -e $E7_ROOT/history.json ]]
        snapshot 1 "$work/original"
        advance before
        snapshot 2 "$work/result"
        jq -e --slurpfile old "$work/original" '.[1:]==$old[0] and .[0].start_commit_sha!=.[1].start_commit_sha' "$work/result" >/dev/null
        mv "$work/result" "$E7_ROOT/history.json" ;;
    verify-all)
        snapshot 3 "$work/restored"
        cmp "$2" "$work/restored" ;;
    verify|after)
        snapshot 2 "$work/restored"
        cmp "$2" "$work/restored"
        if [[ $1 == after ]]; then
            advance after
            snapshot 3 "$work/result"
            jq -e --slurpfile old "$work/restored" '.[1:]==$old[0] and .[0].id>.[1].id' "$work/result" >/dev/null
            mv "$work/result" "$E7_ROOT/updated-history.json"
        fi ;;
    *) echo 'Usage: review-history.sh before | verify SOURCE.json | after SOURCE.json | verify-all UPDATED.json' >&2; exit 2 ;;
esac
