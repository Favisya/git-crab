#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 3 || $# -gt 4 ]]; then
    echo 'usage: gitaly_lab.sh CE_CONTAINER PROJECT_REPOSITORY_RELATIVE_PATH OTHER_REPOSITORY_RELATIVE_PATH [PROJECT_FULL_PATH]' >&2
    exit 2
fi
container=$1
project=$2
other=$3
rails_project=${4:-}
original=${GITALY_UPSTREAM_SOCKET:-/var/opt/gitlab/gitaly/gitaly.socket}
root=${GITALY_STORAGE_ROOT:-/var/opt/gitlab/git-data/repositories}
here=$(cd -- "$(dirname -- "$0")" && pwd)
binary=${GITALY_BIN:-$here/../../interop/gitaly/target/debug/forge-gitaly}
version=$(docker exec "$container" /opt/gitlab/embedded/bin/gitaly --version | sed -n '1p')
if [[ $version != 'Gitaly, version 19.6.2-g0682947' ]]; then
    printf 'Expected pinned Gitaly, got %s\n' "$version" >&2
    exit 1
fi

lab=$(docker exec -u git "$container" mktemp -d /tmp/forge-gitaly.XXXXXXXX)
[[ $lab == /tmp/forge-gitaly.* ]]
trap 'docker exec -u git "$container" rm -rf -- "$lab"' EXIT
docker exec -i -u git "$container" sh -c 'cat > "$1/forge-gitaly" && chmod 700 "$1/forge-gitaly"' sh "$lab" < "$binary"
docker exec -i -u git "$container" sh -c 'cat > "$1/check.rb"' sh "$lab" < "$here/gitaly_find_commit.rb"
docker exec -i -u git "$container" sh -c 'cat > "$1/rails.rb"' sh "$lab" < "$here/gitaly_rails_find_commit.rb"
if [[ -n ${GITALY_GITLAB_SOURCE:-} ]]; then
    source_path=app/assets/javascripts/projects/commits/graphql/queries/commits.query.graphql
    pin=1d622aeef067af01274e9569ac3760c8c15c7e1d
    test "$(git -C "$GITALY_GITLAB_SOURCE" rev-parse HEAD)" = "$pin"
    git -C "$GITALY_GITLAB_SOURCE" show "$pin:$source_path" |
        docker exec -i -u git "$container" sh -c 'cat > "$1/commit-list.graphql"' sh "$lab"
fi
docker exec -u git -e "FORGE_TEST_REF=${GITALY_TEST_REF:-refs/heads/main}" \
    -e "FORGE_CURSOR_BENCH_REF=${GITALY_CURSOR_BENCH_REF:-}" \
    -e "FORGE_CURSOR_BENCH_COUNT=${GITALY_CURSOR_BENCH_COUNT:-0}" \
    -e "FORGE_TEST_FOLLOW_PATH=${GITALY_TEST_FOLLOW_PATH:-}" "$container" bash -euo pipefail -c '
    lab=$1
    upstream=$2
    repository=$3
    project=$4
    other=$5
    rails_project=$6
    ruby=/opt/gitlab/embedded/bin/ruby
    git=/opt/gitlab/embedded/bin/git
    if [[ ! -f $repository/HEAD ]]; then printf "Missing test repository %s\n" "$repository" >&2; exit 1; fi
    umask 077
    mkdir -m 700 "$lab/trusted" "$lab/token"
    "$ruby" -rsecurerandom -e "puts SecureRandom.hex(32)" > "$lab/test-key"
    run_mode() {
        mode=$1
        shift
        "$lab/forge-gitaly" --socket-dir "$lab/$mode" --upstream-socket "$upstream" \
            --storage default --relative-path "$project" --repository "$repository" \
            --git "$git" "$@" > "$lab/$mode/start.log" 2>&1 &
        pid=$!
        for turn in {1..50}; do
            if ! kill -0 "$pid" 2>/dev/null; then cat "$lab/$mode/start.log" >&2; return 1; fi
            if [[ -S $lab/$mode/gitaly.socket ]]; then break; fi
            sleep .1
        done
        test "$(stat -c %a "$lab/$mode/gitaly.socket")" = 600
        if ! "$ruby" "$lab/check.rb" "$upstream" "$lab/$mode/gitaly.socket" "$project" "$other" "$mode" "$lab/test-key" > "$lab/$mode/results.json"; then
            cat "$lab/$mode/start.log" >&2
            return 1
        fi
        kill "$pid"
        wait "$pid" 2>/dev/null || true
        unset pid
    }
    trap '\''if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; fi'\'' EXIT
    run_mode trusted --trusted-unix
    run_mode token --token-file "$lab/test-key"
    if [[ -n $rails_project ]]; then
        "$lab/forge-gitaly" --local-port 0 --token-file "$lab/test-key" --upstream-socket "$upstream" \
            --storage default --relative-path "$project" --repository "$repository" --git "$git" \
            --report-native > "$lab/rails.log" 2>&1 &
        pid=$!
        address=
        for turn in {1..50}; do
            if ! kill -0 "$pid" 2>/dev/null; then cat "$lab/rails.log" >&2; exit 1; fi
            address=$(sed -n "s/^Gitaly read proxy listening on //p" "$lab/rails.log")
            if [[ -n $address ]]; then break; fi
            sleep .1
        done
        test -n "$address"
        FORGE_TEST_PROJECT="$rails_project" FORGE_TEST_GITALY="tcp://$address" \
            FORGE_TEST_GITALY_TOKEN_FILE="$lab/test-key" FORGE_TEST_GITALY_LOG="$lab/rails.log" \
            FORGE_TEST_GITALY_REPORT="$lab/rails.json" \
            /opt/gitlab/bin/gitlab-rails runner -e production "$lab/rails.rb" >&2
        grep -q "^Resolved FindCommit in Rust$" "$lab/rails.log"
        grep -q "^Resolved FindCommits in Rust$" "$lab/rails.log"
        grep -q "^Resolved CommitStats in Rust$" "$lab/rails.log"
        kill "$pid"
        wait "$pid" 2>/dev/null || true
        unset pid
    else
        printf "{}\n" > "$lab/rails.json"
    fi
    "$ruby" -rjson -e '\''results = ARGV.map { |file| JSON.parse(File.read(file)) }; puts JSON.pretty_generate(results.reduce({}, :merge))'\'' \
        "$lab/trusted/results.json" "$lab/token/results.json" "$lab/rails.json"
' lab "$lab" "$original" "$root/$project" "$project" "$other" "$rails_project"
