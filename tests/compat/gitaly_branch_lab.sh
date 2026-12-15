#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
    echo 'usage: gitaly_branch_lab.sh CONTAINER PROJECT_RELATIVE_REPOSITORY_PATH PROJECT_FULL_PATH PROJECT_ID' >&2
    exit 2
fi
container=$1
relative_path=$2
project=$3
id=$4
here=$(cd -- "$(dirname -- "$0")" && pwd)
binary=${GITALY_BIN:-$here/../../interop/gitaly/target/debug/forge-gitaly}
root=${GITALY_STORAGE_ROOT:-/var/opt/gitlab/git-data/repositories}
socket=${GITALY_UPSTREAM_SOCKET:-/var/opt/gitlab/gitaly/gitaly.socket}
owner=${GITALY_TEST_OWNER:?set the owner username of the private test project}
peer=${GITALY_TEST_PEER:?set a QA account without access to the private test project}

test "$(docker exec "$container" /opt/gitlab/embedded/bin/gitaly --version | sed -n '1p')" = 'Gitaly, version 19.6.2-g0682947'
lab=$(docker exec -u git "$container" mktemp -d /tmp/forge-gitaly-branch.XXXXXXXX)
[[ $lab == /tmp/forge-gitaly-branch.* ]]
trap 'docker exec -u git "$container" rm -rf -- "$lab"' EXIT
docker exec -i -u git "$container" sh -c 'cat > "$1/forge-gitaly" && chmod 700 "$1/forge-gitaly"' sh "$lab" < "$binary"
if [[ -n ${GITALY_TEST_PROFILE_ID:-} ]]; then
    profile_bin=${FORGE_CE_PROFILE_BIN:?set the profile writer binary}
    docker exec -i -u git "$container" sh -c 'cat > "$1/forge-ce-profile" && chmod 700 "$1/forge-ce-profile"' sh "$lab" < "$profile_bin"
    docker exec -i -u git "$container" sh -c 'cat > "$1/profile_bridge.rb"' sh "$lab" < "$here/../../interop/ce-web/profile_bridge.rb"
fi
if [[ -n ${GITALY_TEST_PROFILE_STATUS_ID:-} ]]; then
    status_library=${FORGE_CE_PROFILE_STATUS_LIB:?set the profile status library}
    docker exec -i -u git "$container" sh -c 'umask 077; cat > "$1/profile_status_store.so"' sh "$lab" < "$status_library"
    docker exec -i -u git "$container" sh -c 'cat > "$1/profile_status_bridge.rb"' sh "$lab" < "$here/../../interop/ce-web/profile_status_bridge.rb"
fi
if [[ -n ${GITALY_TEST_PROFILE_SSH_KEY_ID:-} ]]; then
    ssh_key_library=${FORGE_CE_PROFILE_SSH_KEY_LIB:?set the profile SSH key writer library}
    docker exec -i -u git "$container" sh -c 'umask 077; cat > "$1/profile_ssh_key_store.so"' sh "$lab" < "$ssh_key_library"
    docker exec -i -u git "$container" sh -c 'cat > "$1/profile_ssh_key_bridge.rb"' sh "$lab" < "$here/../../interop/ce-web/profile_ssh_key_bridge.rb"
fi
if [[ -n ${GITALY_TEST_WORK_ITEM_ID:-} || ${GITALY_TEST_WORK_ITEM_CREATE:-0} == 1 || -n ${GITALY_TEST_MERGE_REQUEST_COMMENT_ID:-} || -n ${GITALY_TEST_MERGE_REQUEST_CREATE_PROBE:-} ]]; then
    issue_library=${FORGE_CE_WORK_ITEM_LIB:?set the work item writer library}
    docker exec -i -u git "$container" sh -c 'umask 077; cat > "$1/work_item_store.so"' sh "$lab" < "$issue_library"
    docker exec -i -u git "$container" sh -c 'umask 077; cat > "$1/work_item_bridge.rb"' sh "$lab" < "$here/../../interop/ce-work-items/work_item_bridge.rb"
fi
if [[ ${GITALY_TEST_BROWSER:-0} == 1 ]]; then
    docker exec -i -u git "$container" sh -c 'cat > "$1/branch.rb"' sh "$lab" < "$here/gitaly_ce_puma.rb"
elif [[ ${GITALY_TEST_UNSIGNED_MERGE:-0} == 1 ]]; then
    docker exec -i -u git "$container" sh -c 'cat > "$1/branch.rb"' sh "$lab" < "$here/gitaly_merge.rb"
else
    docker exec -i -u git "$container" sh -c 'cat > "$1/branch.rb"' sh "$lab" < "$here/gitaly_rails_branch.rb"
fi

docker exec -i -u git "$container" bash -euo pipefail -c '
    lab=$1
    socket=$2
    repo=$3
    relative=$4
    project=$5
    id=$6
    owner=$7
    peer=$8
    root=$9
    race_ref=${10}
    merge_id=${11}
    unsigned_merge=${12}
    profile_id=${13}
    work_item_id=${14}
    work_item_create=${15}
    work_item_comment=${16}
    work_item_comment_manage=${17}
    merge_request_comment_id=${18}
    merge_request_comment_manage=${19}
    merge_request_discussion_resolution=${20}
    diff_discussion_probe=${21}
    create_diff_comments=${22}
    manage_diff_comments=${23}
    manage_drafts=${24}
    profile_status_id=${25}
    manage_metadata=${26}
    create_mr_ref=${27}
    manage_mr_state=${28}
    create_mr_target_id=${29}
    source_delete=${30}
    stock_gitaly=${31}
    profile_ssh_key_id=${32}
    merge_args=()
    if [[ $unsigned_merge == 1 ]]; then
        test -r /var/opt/gitlab/gitaly/config.toml
        if grep -Eq "^[[:space:]]*(signing_key|committer_name|committer_email)[[:space:]]*=[[:space:]]*\"[^\"]+\"" /var/opt/gitlab/gitaly/config.toml; then
            echo "The test requires Gitaly without signing and committer overrides" >&2
            exit 2
        fi
        merge_args=(--native-unsigned-merge)
    fi
    umask 077
    /opt/gitlab/embedded/bin/ruby -rsecurerandom -e "puts SecureRandom.hex(32)" > "$lab/key"
    "$lab/forge-gitaly" --local-port 0 --token-file "$lab/key" --upstream-socket "$socket" \
        --storage default --relative-path "$relative" --repository "$repo" --native-branch-project-id "$id" \
        --native-branch-storage-root "$root" \
        --git /opt/gitlab/embedded/bin/git --report-native "${merge_args[@]}" > "$lab/native.log" 2>&1 &
    pid=$!
    profile_pid=
    trap '\''if [[ -n $profile_pid ]]; then kill "$profile_pid" 2>/dev/null || true; wait "$profile_pid" 2>/dev/null || true; fi
        kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true'\'' EXIT
    if [[ -n $profile_id ]]; then
        [[ $profile_id =~ ^[1-9][0-9]*$ ]]
        printf "%s\n" "postgresql://gitlab@localhost/gitlabhq_production?host=%2Fvar%2Fopt%2Fgitlab%2Fpostgresql" > "$lab/profile-db"
        "$lab/forge-ce-profile" --socket "$lab/profile.sock" --database-url-file "$lab/profile-db" \
            --user-id "$profile_id" > "$lab/profile.log" 2>&1 &
        profile_pid=$!
        for turn in {1..60}; do
            if [[ -S $lab/profile.sock ]]; then break; fi
            if ! kill -0 "$profile_pid" 2>/dev/null; then cat "$lab/profile.log" >&2; exit 1; fi
            sleep .1
        done
        test -S "$lab/profile.sock"
        export FORGE_TEST_PROFILE_SOCKET="$lab/profile.sock" FORGE_TEST_PROFILE_ID="$profile_id"
    fi
    for turn in {1..50}; do
        address=$(sed -n "s/^Gitaly read proxy listening on //p" "$lab/native.log")
        if [[ -n $address ]]; then break; fi
        if ! kill -0 "$pid" 2>/dev/null; then cat "$lab/native.log" >&2; exit 1; fi
        sleep .1
    done
    test -n "$address"
    if ! FORGE_TEST_GITALY="tcp://$address" FORGE_TEST_GITALY_LOG="$lab/native.log" \
        FORGE_TEST_GITALY_TOKEN_FILE="$lab/key" FORGE_TEST_PROJECT="$project" FORGE_TEST_PROJECT_ID="$id" \
        FORGE_TEST_BARE_REPOSITORY="$repo" FORGE_TEST_OWNER="$owner" FORGE_TEST_PEER="$peer" \
        FORGE_TEST_RACE_REF="$race_ref" \
        FORGE_TEST_MERGE_ID="$merge_id" \
        FORGE_TEST_SOURCE_DELETE="$source_delete" FORGE_TEST_STOCK_GITALY="$stock_gitaly" \
        FORGE_TEST_WORK_ITEM_ID="$work_item_id" \
        FORGE_TEST_WORK_ITEM_CREATE="$work_item_create" \
        FORGE_TEST_WORK_ITEM_COMMENT="$work_item_comment" \
        FORGE_TEST_WORK_ITEM_COMMENT_MANAGE="$work_item_comment_manage" \
        FORGE_TEST_MERGE_REQUEST_COMMENT_ID="$merge_request_comment_id" \
        FORGE_TEST_MERGE_REQUEST_COMMENT_MANAGE="$merge_request_comment_manage" \
        FORGE_TEST_MERGE_REQUEST_DISCUSSION_RESOLUTION="$merge_request_discussion_resolution" \
        FORGE_TEST_DIFF_DISCUSSION_PROBE="$diff_discussion_probe" \
        FORGE_TEST_MERGE_REQUEST_DIFF_COMMENT="$create_diff_comments" \
        FORGE_TEST_MERGE_REQUEST_DIFF_COMMENT_MANAGE="$manage_diff_comments" \
        FORGE_TEST_MERGE_REQUEST_DRAFTS="$manage_drafts" \
        FORGE_TEST_PROFILE_STATUS_ID="$profile_status_id" \
        FORGE_TEST_PROFILE_STATUS_LIB="$lab/profile_status_store.so" \
        FORGE_TEST_PROFILE_SSH_KEY_ID="$profile_ssh_key_id" \
        FORGE_TEST_PROFILE_SSH_KEY_LIB="$lab/profile_ssh_key_store.so" \
        FORGE_TEST_MERGE_REQUEST_CREATE_PROBE="$create_mr_ref" \
        FORGE_TEST_MERGE_REQUEST_METADATA="$manage_metadata" \
        FORGE_TEST_MERGE_REQUEST_STATE="$manage_mr_state" \
        FORGE_TEST_MERGE_REQUEST_TARGET_ID="$create_mr_target_id" \
        FORGE_TEST_WORK_ITEM_LIB="$lab/work_item_store.so" \
        /opt/gitlab/bin/gitlab-rails runner -e production "$lab/branch.rb"; then
        cat "$lab/native.log" >&2
        exit 1
    fi
' lab "$lab" "$socket" "$root/$relative_path" "$relative_path" "$project" "$id" "$owner" "$peer" "$root" "${GITALY_TEST_RACE_REF:-}" "${GITALY_TEST_MERGE_ID:-}" "${GITALY_TEST_UNSIGNED_MERGE:-0}" "${GITALY_TEST_PROFILE_ID:-}" "${GITALY_TEST_WORK_ITEM_ID:-}" "${GITALY_TEST_WORK_ITEM_CREATE:-0}" "${GITALY_TEST_WORK_ITEM_COMMENT:-0}" "${GITALY_TEST_WORK_ITEM_COMMENT_MANAGE:-0}" "${GITALY_TEST_MERGE_REQUEST_COMMENT_ID:-}" "${GITALY_TEST_MERGE_REQUEST_COMMENT_MANAGE:-0}" "${GITALY_TEST_MERGE_REQUEST_DISCUSSION_RESOLUTION:-0}" "${GITALY_TEST_DIFF_DISCUSSION_PROBE:-}" "${GITALY_TEST_MERGE_REQUEST_DIFF_COMMENT:-0}" "${GITALY_TEST_MERGE_REQUEST_DIFF_COMMENT_MANAGE:-0}" "${GITALY_TEST_MERGE_REQUEST_DRAFTS:-0}" "${GITALY_TEST_PROFILE_STATUS_ID:-}" "${GITALY_TEST_MERGE_REQUEST_METADATA:-0}" "${GITALY_TEST_MERGE_REQUEST_CREATE_PROBE:-}" "${GITALY_TEST_MERGE_REQUEST_STATE:-0}" "${GITALY_TEST_MERGE_REQUEST_TARGET_ID:-}" \
    "${GITALY_TEST_SOURCE_DELETE:-}" "${GITALY_TEST_STOCK_GITALY:-0}" "${GITALY_TEST_PROFILE_SSH_KEY_ID:-}"
