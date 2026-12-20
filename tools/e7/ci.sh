#!/usr/bin/env bash
# Run only against isolated benchmark instances. Shell jobs execute as the local user.
set -euo pipefail
umask 077
dir=$E7_ROOT/ci
pidfile=$E7_ROOT/runner.pid
config=$dir/config.toml
name=$E7_LABEL-ci
runner_base=${E7_RUNNER_BASE:-$E7_BASE}
[[ $E7_BASE =~ ^https?://127\.0\.0\.1:[0-9]+$ && $runner_base =~ ^https?://127\.0\.0\.1:[0-9]+$ ]]
[[ $E7_LABEL =~ ^e7[a-f0-9]{8}$ ]]
path=$(jq -er .owner.username "$E7_CREDS")/$name
auth=$(jq -er '.owner.token | select(length > 0) | "PRIVATE-TOKEN: " + .' "$E7_CREDS")
mkdir -p "$dir"
export GIT_CONFIG_GLOBAL=/dev/null GIT_SSL_CAINFO=$E7_CA GIT_TERMINAL_PROMPT=0

api() {
    local method=$1 path=$2
    shift 2
    curl -qfsS --noproxy '*' --cacert "$E7_CA" --max-time 30 --header @- \
        -X "$method" "$E7_BASE/api/v4$path" "$@" <<<"$auth"
}

check_project() {
    jq -er --arg path "$path" 'select(.visibility == "private" and .path_with_namespace == $path) | .id'
}

prepare() {
    api POST /projects --json "{\"name\":\"$name\",\"visibility\":\"private\",\"auto_devops_enabled\":false}" |
        check_project > "$dir/project"
    git init -q -b main "$dir/repo"
    cp tools/e7/ci.yml "$dir/repo/.gitlab-ci.yml"
    cd "$dir/repo"
    openssl dgst -shake256 -xoflen 65536 -binary <<<forge-e7 > payload.bin
    git add .gitlab-ci.yml payload.bin
    if [[ ${E8_PAIRED:-} == 1 ]]; then
        printf '# Interface parity\n' > README.md
        git add README.md
    fi
    export GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z
    git -c user.name="CI Benchmark" -c user.email=ci@example.invalid commit -qm "Verify artifact across two stages"
    git rev-parse HEAD > "$dir/head"
    GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader \
        GIT_CONFIG_VALUE_0="Authorization: Basic $(jq -er '.owner | [.username,.token] | join(":") | @base64' "$E7_CREDS")" \
        git push -q "$E7_BASE/$path.git" main
}

inherit() {
    local source=$E7_ROOT/source.json head
    [[ $E8_REPLAY == 1 && ! -e $dir/repo ]]
    head=$(jq -er .ci.sha "$source")
    [[ $head =~ ^[0-9a-f]{40}$ ]]
    # Verify the inherited job definition before registering a shell runner.
    mkdir "$dir/repo"
    GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader \
        GIT_CONFIG_VALUE_0="Authorization: Basic $(jq -er '.owner | [.username,.token] | join(":") | @base64' "$E7_CREDS")" \
        timeout 90 git clone -q --bare --no-tags "$E7_BASE/$path.git" "$dir/history"
    [[ $(git -C "$dir/history" rev-parse refs/heads/main) == "$head" ]]
    git -C "$dir/history" show "$head:.gitlab-ci.yml" > "$dir/inherited.yml"
    if jq -e '.supplemental | has("standalone_push")' "$source" >/dev/null; then
        cmp "$dir/inherited.yml" tools/e7/ci.yml
        printf '# Interface parity\n' | cmp - <(git -C "$dir/history" show "$head:README.md")
        [[ $(git -C "$dir/history" rev-parse refs/heads/e8-proof-a) == "$head" ]]
    else
        # Older frozen runs only contain the API workflow.
        sed '/e8-proof-/d' tools/e7/ci.yml | cmp - "$dir/inherited.yml"
    fi
    git -C "$dir/history" show "$head:payload.bin" > "$dir/repo/payload.bin"
    openssl dgst -shake256 -xoflen 65536 -binary <<<forge-e7 | cmp - "$dir/repo/payload.bin"
    echo "$head" > "$dir/head"
    check_inherited
}

check_inherited() {
    local source=$E7_ROOT/source.json first last
    first=$(jq -er .pipelines.first "$source")
    last=$(jq -er .pipelines.last "$source")
    [[ $first =~ ^[1-9][0-9]*$ && $last =~ ^[1-9][0-9]*$ && $first -lt $last ]]
    check_history "$first" "$last" inherited
    [[ $(sha256sum < "$dir/expected" | cut -d' ' -f1) == "$(jq -er .pipelines.last_artifact_sha256 "$source")" ]]
}

running() {
    [[ -s $pidfile ]] && grep -zFxq -- "$config" "/proc/$(<"$pidfile")/cmdline" 2>/dev/null
}

start() {
    [[ ! -s $dir/runner && ! -s $pidfile ]]
    api GET "$project" | check_project > /dev/null
    api GET "$project/repository/branches/main" | jq -e --arg sha "$head" '.commit.id == $sha' >/dev/null
    local runner
    local -a clean=(env -i "PATH=$PATH" LANG=C.UTF-8 "HOME=$dir")
    runner=$(api POST /user/runners --json "{\"runner_type\":\"project_type\",\"project_id\":$id,\"tag_list\":[\"paired-ci-benchmark\"],\"run_untagged\":false}")
    jq -er .id <<<"$runner" > "$dir/runner"
    cd "$dir"
    : > "$config"
    jq -er .token <<<"$runner" |
        "${clean[@]}" bash -c 'read -r CI_SERVER_TOKEN; export CI_SERVER_TOKEN; exec "$@"' -- \
            "$GITLAB_RUNNER" register --non-interactive --config "$config" --name "$name" \
            --url "$runner_base" --clone-url "$runner_base" --tls-ca-file "$E7_CA" \
            --executor shell --builds-dir "$dir/builds" --cache-dir "$dir/cache" > register.log 2>&1
    sed -i 's/^check_interval = .*/check_interval = 1/' "$config"
    grep -qx 'check_interval = 1' "$config"
    "${clean[@]}" "$GITLAB_RUNNER" run --config "$config" > runner.log 2>&1 < /dev/null &
    echo $! > "$pidfile"
    for _ in {1..100}; do
        if running && grep -q 'Configuration loaded' runner.log; then return; fi
        sleep 0.1
    done
    echo "Runner startup timed out" >&2
    exit 1
}

stop() {
    if running; then
        kill -QUIT "$(<"$pidfile")"
        for _ in {1..150}; do
            if ! running; then break; fi
            sleep 0.1
        done
        if running; then echo "Runner shutdown timed out" >&2; exit 1; fi
    fi
    : > "$pidfile"
    if [[ -s $dir/runner ]]; then
        api GET "$project" | check_project > /dev/null
        api DELETE "/runners/$(<"$dir/runner")" -o /dev/null
        : > "$dir/runner"
        : > "$config"
    fi
}

check_pipeline() {
    local jobs producer consumer expected
    jobs=$(api GET "$project/pipelines/$pipeline/jobs" | jq -ce --arg sha "$head" --arg mode "${1:-}" '
        select(length == 2 and all(.[]; .status == "success" and .commit.id == $sha
            and ($mode == "inherited" or (.queued_duration | type == "number" and . >= 0))))
        | map({key:.name, value:{id,queue_ms:(if $mode=="inherited" then null else (.queued_duration*1000000 | round)/1000 end)}}) | from_entries')
    producer=$(jq -er .producer.id <<<"$jobs")
    consumer=$(jq -er .consumer.id <<<"$jobs")
    api GET "$project/jobs/$producer/artifacts" -o "$dir/artifact.zip"
    api GET "$project/jobs/$consumer/trace" -o "$dir/trace"
    { cat "$dir/repo/payload.bin"; echo "$pipeline-$head"; } > "$dir/expected"
    unzip -p "$dir/artifact.zip" assembled.bin | cmp - "$dir/expected"
    expected=$(sha256sum < "$dir/expected")
    grep -Fq "${expected%% *}  assembled.bin" "$dir/trace"
    if [[ ${1:-} == inherited ]]; then return; fi
    queue=$(jq -c '{producer_queue_ms:.producer.queue_ms,consumer_queue_ms:.consumer.queue_ms,
        queue_ms:(((.producer.queue_ms + .consumer.queue_ms)*1000 | round)/1000)}' <<<"$jobs")
}

record_error() {
    if [[ -n ${started:-} ]]; then
        jq -cn --argjson us "$(( ${EPOCHREALTIME/./} - started ))" --argjson timeout "${timed_out:-false}" \
            '{op:"ci.pipeline",ms:($us/1000),ok:false,timeout:$timeout}'
    fi
}

run() {
    local submitted finished row status deadline previous=0
    [[ $E7_N =~ ^[1-9][0-9]*$ ]]
    if [[ -s $dir/last ]]; then previous=$(<"$dir/last")
    elif [[ ${E8_REPLAY:-} == 1 ]]; then previous=$(jq -er .pipelines.last "$E7_ROOT/source.json"); fi
    trap record_error EXIT
    for ((i=0; i<E7_N; i++)); do
        started=${EPOCHREALTIME/./}
        running
        # Keep all 20 timed submissions on the API. Only the second E8 warm-up uses Git.
        local push=false
        if [[ $i == 1 && ${E7_WARMUP:-0} == 1 ]] && { [[ ${E8_PAIRED:-0} == 1 ]] ||
            { [[ ${E8_REPLAY:-0} == 1 ]] && jq -e '.supplemental.standalone_push.passed' "$E7_ROOT/source.json" >/dev/null; }; }; then
            push=true
            row=$(bash tools/e8/push.sh "$id" "$head" "$path")
        else
            row=$(api POST "$project/pipeline" --json '{"ref":"main"}')
        fi
        submitted=${EPOCHREALTIME/./}
        pipeline=$(jq -er --arg sha "$head" 'select(.sha == $sha) | .id' <<<"$row")
        [[ $pipeline =~ ^[1-9][0-9]*$ && $pipeline -gt $previous ]]
        previous=$pipeline
        deadline=$((SECONDS+120))
        while true; do
            status=$(api GET "$project/pipelines/$pipeline" | jq -er .status)
            if [[ $status == success ]]; then break; fi
            if [[ $status =~ ^(canceled|failed|skipped)$ ]] || (( SECONDS > deadline )) || ! running; then
                if (( SECONDS > deadline )); then timed_out=true; fi
                echo "Pipeline $pipeline stopped at $status" >&2
                exit 1
            fi
            sleep 0.2
        done
        finished=${EPOCHREALTIME/./}
        check_pipeline
        if $push; then echo "$pipeline" > "$dir/verified-push"; fi
        if [[ ! -s $dir/first ]]; then echo "$pipeline" > "$dir/first"; fi
        echo "$pipeline" > "$dir/last"
        jq -c --argjson us "$((finished-started))" --argjson submit "$((submitted-started))" \
            '. + {op:"ci.pipeline",ms:($us/1000),submit_ms:($submit/1000),ok:true,bytes:65536}' <<<"$queue"
        started=
    done
}

check_history() {
    local pipeline denied
    for pipeline in "$1" "$2"; do
        api GET "$project/pipelines/$pipeline" | jq -e --arg sha "$head" '.status == "success" and .sha == $sha' >/dev/null
        check_pipeline "${3:-}"
    done
    denied=$(jq -er '"PRIVATE-TOKEN: " + .outsider.token' "$E7_CREDS" |
        curl -qsS --noproxy '*' --cacert "$E7_CA" --max-time 30 --header @- -o /dev/null -w '%{http_code}' \
            "$E7_BASE/api/v4$project/pipelines/$pipeline")
    [[ $denied == 404 ]]
}

verify() {
    # Keep expected pointing at the final measured artifact for the manifest.
    if [[ ${E8_REPLAY:-} == 1 ]]; then check_inherited; fi
    check_history "$(<"$dir/first")" "$(<"$dir/last")"
    jq -cn --arg sha "$head" '{op:"ci",sha:$sha,jobs:["producer","consumer"],status:"success",artifact_verified:true,outsider:404}'
}

if [[ $1 == prepare ]]; then prepare; exit; fi
if [[ $1 == cleanup && ! -s $dir/project ]]; then exit; fi
id=$(<"$dir/project")
[[ $id =~ ^[0-9]+$ ]]
project=/projects/$id
case $1 in
    inherit) inherit ;;
    start|run|verify) head=$(<"$dir/head"); "$1" ;;
    stop) stop ;;
    cleanup)
        stop
        if [[ ${E8_REPLAY:-} == 1 ]]; then exit; fi
        api GET "$project" | check_project > /dev/null
        api DELETE "$project" -o /dev/null
        : > "$dir/project" ;;
    *) exit 2 ;;
esac
