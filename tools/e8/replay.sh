#!/usr/bin/env bash
# A separate Bash keeps errexit active even if a caller uses "if ! ...".
if [[ ${BASH_SOURCE[0]} != "$0" ]]; then
    e8_replay_read() { bash tools/e8/replay.sh read "$@"; }
    e8_replay_start() { bash tools/e8/replay.sh start; }
    e8_replay_stop() { bash tools/e8/replay.sh stop; }
    return
fi

set -euo pipefail
umask 077
[[ $E8_REPLAY == 1 && $E7_LABEL =~ ^e7[a-f0-9]{8}$ ]]
source tools/e7/phases.sh
source tools/e8/exchange.sh

# Call after target ce|forge, passing the opposite round A state JSON.
inherit() {
    local side owner name id iid deleted witness= source=$E7_ROOT/source.json
    [[ ! -e $source && ! -e $E7_ROOT/inherited ]]
    case $E7_SIDE in
        ce) side=forge ;;
        forge) side=ce ;;
        *) return 1 ;;
    esac
    jq -e --arg origin "$E7_LABEL-$side" '
      select(.origin==$origin and .events==44 and .marker.retried and .marker.outsider==404
             and .marker.project_id==.projects.ui and .git.branches==32
             and ([.work_item,.marker.iid,.marker.deleted] |
                  (unique | length==3) and all(.[]; type=="number" and .>0 and .==floor)))' "$1" > "$source"
    owner=$(jq -er '.owner.username' "$E7_CREDS")
    [[ $owner =~ ^[a-zA-Z0-9_-]+$ ]]
    mkdir -p "$E7_ROOT"/{git,ci,registry}
    for name in git ci registry ui; do
        e8_api 200 owner GET "$owner%2F$E7_LABEL-$name"
        id=$(jq -er --arg path "$owner/$E7_LABEL-$name" \
            'select(.visibility=="private" and .path_with_namespace==$path) | .id' "$E7_ROOT/response")
        [[ $id =~ ^[1-9][0-9]*$ ]]
        e8_api 404 outsider GET "$id"
        case $name in
            git) echo "$id" > "$E7_ROOT/git/id" ;;
            ci|registry) echo "$id" > "$E7_ROOT/$name/project" ;;
            ui) jq --argjson id "$id" '{id:$id,iid:.work_item,cycles:(.events/2)}' "$source" > "$E7_ROOT/ui.json" ;;
        esac
    done
    id=$(jq -er .id "$E7_ROOT/ui.json")
    iid=$(jq -er .marker.iid "$source")
    deleted=$(jq -er .marker.deleted "$source")
    [[ $iid =~ ^[1-9][0-9]*$ && $deleted =~ ^[1-9][0-9]*$ ]]
    e8_api 404 owner GET "$id/issues/$deleted"
    e8_api 404 outsider GET "$id/issues/$iid"
    e8_api 200 owner GET "$id/issues/$iid"
    jq -e --slurpfile a "$source" --argjson project "$id" '
      select(.title==$a[0].origin and .project_id==$project and .iid==$a[0].marker.iid)
      | {origin:.title,marker:($a[0].marker+{id,iid,project_id})}' "$E7_ROOT/response" > "$E7_ROOT/marker.json"
    client git inherit
    for name in api ui; do
        client "$name" verify | jq -e --arg n "$name" --slurpfile a "$source" '.==$a[0][$n]' >/dev/null
    done
    client registry inherit
    client ci inherit
    jq -er .origin "$E7_ROOT/marker.json" > "$E7_ROOT/inherited"
}

# Never provision credentials until both applications can read the other's data.
case "$1" in
    read) inherit "$2" ;;
    start)
        [[ $(<"$E7_RUN/ce/inherited") == "$E7_LABEL-forge" &&
            $(<"$E7_RUN/forge/inherited") == "$E7_LABEL-ce" ]]
        jq -e --arg label "$E7_LABEL" '.passed==true and .run_id==$label' "$E7_RUN/admitted.json" >/dev/null
        client git keys
        client ci start ;;
    stop)
        status=0
        if [[ -s $E7_ROOT/ci/runner || -s $E7_ROOT/runner.pid ]]; then client ci stop || status=1; fi
        client git cleanup || status=1
        exit "$status" ;;
    *) exit 2 ;;
esac
