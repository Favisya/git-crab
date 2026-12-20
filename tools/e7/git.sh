#!/usr/bin/env bash
# Paired Git over HTTPS and SSH against disposable, private E7 projects.
set -euo pipefail
umask 077
export LC_ALL=C GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_TERMINAL_PROMPT=0
export GIT_AUTHOR_NAME=Benchmark GIT_AUTHOR_EMAIL=bench@example.invalid
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
export GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z'
export GIT_SSL_CAINFO=$E7_CA GIT_SSH_VARIANT=ssh NO_PROXY=127.0.0.1
[[ $E7_BASE =~ ^https://127\.0\.0\.1:[0-9]+$ && $E7_SSH_PORT =~ ^[0-9]+$ ]]
[[ $E7_LABEL =~ ^e7[a-f0-9]{8}$ ]]
state=$E7_ROOT/git
repo=$state/repo
name=$E7_LABEL-git
path=$(jq -er '.owner.username' "$E7_CREDS")/$name.git
https=$E7_BASE/$path
ssh=ssh://git@127.0.0.1:$E7_SSH_PORT/$path

api() {
    local role=$1 method=$2 endpoint=$3
    shift 3
    jq -er --arg r "$role" '"PRIVATE-TOKEN: " + .[$r].token' "$E7_CREDS" |
        curl -qfsS --noproxy '*' --cacert "$E7_CA" --max-time 60 -H @- \
            -X "$method" "$E7_BASE/api/v4$endpoint" "$@"
}

as_user() {
    local protocol=$1 role=$2
    unset GIT_CONFIG_COUNT GIT_CONFIG_VALUE_0 GIT_SSH_COMMAND
    if [[ $protocol == https ]]; then
        GIT_CONFIG_VALUE_0=$(jq -er --arg r "$role" \
            '.[$r] | "Authorization: Basic " + ((.username + ":" + .token) | @base64)' "$E7_CREDS")
        export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader GIT_CONFIG_VALUE_0
    else
        printf -v GIT_SSH_COMMAND '%q ' ssh -F /dev/null -i "${3:-$state/$role}" -o BatchMode=yes \
            -o IdentitiesOnly=yes -o HostKeyAlias=e7 -o StrictHostKeyChecking=yes \
            -o GlobalKnownHostsFile=/dev/null -o "UserKnownHostsFile=$state/known_hosts" -o ConnectTimeout=10
        export GIT_SSH_COMMAND
    fi
}

prepare() {
    mkdir -p "$state"
    [[ ! -e $repo ]]
    git init --quiet -b main "$repo"
    openssl dgst -shake256 -xoflen 524288 -binary <<<forge-e7-git | split -d -b 8192 --additional-suffix=.bin - "$repo/file-"
    for i in {00..63}; do
        git -C "$repo" add "file-$i.bin"
        git -C "$repo" commit -qm "Commit $i"
    done
    for i in {01..31}; do
        git -C "$repo" branch "feature-$i" "HEAD~$((10#$i))"
    done
    api owner POST /projects --json "{\"name\":\"$name\",\"visibility\":\"private\",\"auto_devops_enabled\":false}" |
        jq -er --arg path "$path" 'select(.visibility == "private" and (.path_with_namespace + ".git") == $path) | .id' > "$state/id"
    as_user https owner
    git -C "$repo" push --quiet --all "$https" 2>"$state/seed.log"
    for role in developer reporter; do
        level=20
        if [[ $role == developer ]]; then level=30; fi
        uid=$(api "$role" GET /user | jq -er .id)
        api owner POST "/projects/$(<"$state/id")/members" \
            --json "{\"user_id\":$uid,\"access_level\":$level}" >/dev/null
    done
    keys
}

keys() {
    local role key suffix=
    if [[ ${E8_REPLAY:-} == 1 ]]; then suffix=-b; fi
    for role in developer reporter outsider; do
        ssh-keygen -q -t ed25519 -N '' -C "$name-$role$suffix" -f "$state/$role"
        key=$(jq -nc --arg key "$(<"$state/$role.pub")" --arg title "$name-$role$suffix" '{$key,$title}')
        api "$role" POST /user/keys --json "$key" | jq -er .id > "$state/$role.id"
    done
    known_host
}

known_host() {
    if [[ $E7_SIDE == ce ]]; then
        docker exec "$E7_CE_CONTAINER" cat /etc/gitlab/ssh_host_ed25519_key.pub
    else
        ssh-keygen -y -f "$E7_FORGE_HOST_KEY"
    fi | sed 's/^/e7 /' > "$state/known_hosts"
}

timed() {
    local op=$1 start=$EPOCHREALTIME end us ok=true
    shift
    timeout 90 git "$@" || ok=false
    end=$EPOCHREALTIME
    us=$(( ${end/./} - ${start/./} ))
    printf '{"op":"%s","ms":%d.%03d,"ok":%s}\n' "$op" "$((us/1000))" "$((us%1000))" "$ok"
    [[ $ok == true ]]
}

refs() {
    git -C "$repo" for-each-ref --format='%(objectname)%09%(refname)' refs/heads/
}

inherit() {
    local role
    [[ $E8_REPLAY == 1 && ! -e $repo ]]
    for role in owner developer reporter outsider; do
        api "$role" GET /user | jq -e --arg r "$role" --slurpfile c "$E7_CREDS" \
            '.username==$c[0][$r].username and .id==($c[0][$r].id|tonumber)' >/dev/null
    done
    as_user https reporter
    timeout 90 git clone -q --bare --no-tags "$https" "$repo"
    [[ $(git -C "$repo" rev-parse main) == "$(jq -er .git.main "$E7_ROOT/source.json")" ]]
    [[ $(refs | sha256sum | cut -d' ' -f1) == "$(jq -er .git.refs "$E7_ROOT/source.json")" ]]
    api developer GET "/projects/$(<"$state/id")/repository/branches/feature-02" |
        jq -e '.protected and .can_push==false' >/dev/null
}

run() {
    local protocol i branch copy round=$E7_ROUND
    if [[ ${E8_REPLAY:-} == 1 ]]; then round=b-$round; fi
    [[ $E7_N =~ ^[1-9][0-9]*$ ]]
    for ((i=1; i<=E7_N; ++i)); do
        for protocol in https ssh; do
            copy=$(mktemp -d "$state/clone.XXXXXX")
            as_user "$protocol" reporter
            timed "git.$protocol.clone" clone -q "${!protocol}" "$copy"
            [[ $(git -C "$copy" rev-parse HEAD) == "$(git -C "$repo" rev-parse main)" ]]
            git -C "$copy" for-each-ref --format='%(objectname)%09refs/heads/%(refname:strip=3)' refs/remotes/origin/ |
                grep -v 'refs/heads/HEAD$' | diff -u <(refs) -
            # Keep A's open MR on feature-01 and its protected feature-02 intact.
            case "${E8_REPLAY:-}:$protocol" in
                1:https) branch=feature-03 ;;
                1:ssh) branch=feature-04 ;;
                *:https) branch=feature-01 ;;
                *:ssh) branch=feature-02 ;;
            esac
            git -C "$copy" switch -q "$branch"
            openssl dgst -shake256 -xoflen 8192 -binary <<<"$protocol-$round-$i" > "$copy/file-00.bin"
            git -C "$copy" commit -qam "Push $protocol $round $i"
            as_user "$protocol" developer
            timed "git.$protocol.push" -C "$copy" push -q origin "$branch"
            git -C "$repo" fetch -q --no-tags "$copy" "$branch:$branch"
            rm -rf -- "$copy"
        done
    done
}

denied() {
    local expected=$1
    shift
    if timeout 60 git "$@" > /dev/null 2>"$state/denied.log"; then
        echo "Unexpected Git access over $protocol" >&2
        exit 1
    fi
    if [[ $protocol == ssh ]]; then
        expected="exec request failed on channel|$expected"
    fi
    grep -Eq "$expected" "$state/denied.log" || { cat "$state/denied.log" >&2; exit 1; }
}

verify() {
    local protocol url
    for protocol in https ssh; do
        url=${!protocol}
        as_user "$protocol" outsider
        denied 'could not be found|not found' ls-remote "$url"
        as_user "$protocol" reporter
        denied 'not allowed to push|error: 403' -C "$repo" push -q "$url" HEAD:refs/heads/reporter-denied
        git ls-remote --heads "$url" | sort -k2 | diff -u <(refs) -
    done
    [[ $(refs | wc -l) == 32 && $(git -C "$repo" rev-list --count main) == 64 ]]
    jq -nc --arg main "$(git -C "$repo" rev-parse main)" --arg refs "$(refs | sha256sum | cut -d' ' -f1)" \
        '{$main,$refs,branches:32,reporter:"read-only",developer:"write",outsider:"denied"}'
}

cleanup() {
    local role rc=0
    for role in developer reporter outsider; do
        if [[ -s $state/$role.id ]]; then
            if api "$role" DELETE "/user/keys/$(<"$state/$role.id")" >/dev/null; then
                : > "$state/$role.id"
                : > "$state/$role"
            else
                rc=1
            fi
        fi
    done
    if [[ ${E8_REPLAY:-} != 1 && -s $state/id ]]; then
        api owner DELETE "/projects/$(<"$state/id")" >/dev/null && : > "$state/id" || rc=1
    fi
    return "$rc"
}

case "$1" in
    prepare|inherit|keys|run|verify|cleanup) "$1" ;;
    revoke|revoked-read|revoked-durable) source tools/e8/revoke.sh ;;
    *) exit 2 ;;
esac
