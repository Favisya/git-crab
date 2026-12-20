#!/usr/bin/env bash
# Stop writers in the disposable Omnibus lab. Leave PostgreSQL available for read-only export.
set -euo pipefail
umask 077
: "${E7_CE_CONTAINER:?set the disposable CE container name}"
[[ $# == 2 && $1 == --stop-synthetic && $2 == /* && ! -e $2 ]] || {
    echo 'Usage: bash tools/e8/fence.sh --stop-synthetic /new/private/directory' >&2
    exit 2
}
ce=$E7_CE_CONTAINER
[[ $ce =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]*$ ]]
[[ $(docker port "$ce" 8080/tcp) == 127.0.0.1:3457 ]]
[[ $(docker inspect "$ce" -f '{{.Image}}') == sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831 ]]
mkdir -m 700 "$2"
# All external ingress and independently deployed registries must already be stopped.
docker exec -i "$ce" bash -seu > "$2/queues" <<'DRAIN'
set -o pipefail
stop_service() {
    local state
    # gitlab-ctl can time out before Puma has drained its last request.
    # Require an observed stop before advancing to the next dependency.
    gitlab-ctl stop "$1" >&2 || true
    for _ in {1..90}; do
        state=$(gitlab-ctl status "$1" || true)
        if [[ $state == "down: $1:"* ]]; then return 0; fi
        [[ $state == "run: $1:"* ]] || return 1
        sleep 1
    done
    return 1
}
for service in nginx sshd gitlab-kas gitlab-workhorse puma registry; do
    stop_service "$service"
done
# Wait for active pollers to drain to one. During TERM, Sidekiq can requeue
# that job alongside its successor. Preserve both distinct Redis records.
poller='require "json"
items = STDIN.each_line.map { |line| JSON.parse(line) }
abort unless items.length == Integer(ARGV.first || 1)
if ARGV.empty?
  job = items.first
  job = job["payload"] if job.key?("payload")
  items = [job.is_a?(String) ? JSON.parse(job) : job]
else
  abort unless items.all? { |job| job["queue"] == "default" && !job["jid"].to_s.empty? }
  abort unless items.map { |job| job["jid"] }.uniq.length == items.length
end
abort unless items.all? { |job| job["class"] == "Authz::ProjectAuthorizations::RefreshWorker" && job["args"] == [1] }'
authz() {
    gitlab-psql -XAt -v ON_ERROR_STOP=1 -c "SELECT count(*) FROM authz_refresh_events WHERE status=1"
}
ready() {
    local queues n=0 count
    queues=$(gitlab-redis-cli --raw smembers queues) || return 1
    for queue in $queues; do
        count=$(gitlab-redis-cli --raw llen "queue:$queue") || return 1
        [[ $count =~ ^[0-9]+$ ]] || return 1
        n=$((n+count))
    done
    echo "$n"
}
only_pollers() {
    [[ $1 == 0 ]] && return 0
    [[ $1 == 1 || $1 == 2 ]] || return 1
    gitlab-redis-cli --raw lrange queue:default 0 -1 | /opt/gitlab/embedded/bin/ruby -e "$poller" "$1"
}
drain() {
    local idle deadline pending workers worker busy
    idle=0
    # Authz::ProjectAuthorizations::RefreshWorker runs for up to four minutes.
    # Leave another 30 seconds for the last events and two quiet samples.
    deadline=$((SECONDS + 270))
    while ((SECONDS < deadline)); do
        pending=$(ready)
        workers=$(gitlab-redis-cli --raw smembers processes)
        if [[ -z $workers ]]; then idle=0; sleep 1; continue; fi
        for worker in $workers; do
            busy=$(gitlab-redis-cli --raw hget "$worker" busy)
            # A Sidekiq restart can expire a heartbeat between SMEMBERS and
            # HGET. Require a fresh, complete sample before declaring idle.
            if [[ -z $busy ]]; then pending=$((pending+1)); continue; fi
            [[ $busy =~ ^[0-9]+$ ]]
            if [[ $busy == 1 ]] && gitlab-redis-cli --raw hvals "$worker:work" |
                /opt/gitlab/embedded/bin/ruby -e "$poller"; then
                continue
            fi
            pending=$((pending+busy))
        done
        if ((pending == 0)) && [[ $(authz) == 0 ]]; then idle=$((idle+1)); else idle=0; fi
        if ((idle >= 2)); then break; fi
        sleep 1
    done
    ((idle >= 2)) || { echo 'No two complete idle Sidekiq samples before the drain deadline' >&2; return 1; }
    stop_service sidekiq
}
state=$(gitlab-ctl status sidekiq || true)
if [[ $state == 'run: sidekiq:'* ]]; then
    # Cron can enqueue maintenance between the quiet samples and TERM.
    # Leave ingress closed and let CE process any late jobs before the
    # snapshot. Never discard work or restart an already fenced Sidekiq.
    for pass in 1 2 3; do
        drain
        pending=$(ready)
        if only_pollers "$pending" && [[ $(authz) == 0 ]]; then break; fi
        (( pass < 3 )) || { echo "CE queues did not drain" >&2; exit 1; }
        echo "Draining late CE work after Sidekiq stop ($pending ready)" >&2
        gitlab-ctl start sidekiq >&2
    done
else
    [[ $state == 'down: sidekiq:'* ]]
fi
stop_service gitaly
[[ $(authz) == 0 ]]
pending=$(ready)
only_pollers "$pending"
echo "ready $pending"
if [[ $pending != 0 ]]; then
    echo "idle_authz_poller $pending"
fi
echo 'pending_authz_events 0'
for key in retry schedule; do
    count=$(gitlab-redis-cli --raw zcard "$key")
    [[ $count =~ ^[0-9]+$ ]]
    echo "$key $count"
    gitlab-redis-cli --raw zrange "$key" 0 -1 withscores | sha256sum
done
gitlab-redis-cli --raw save | grep -Fxq OK
stop_service redis
stop_service logrotate
DRAIN
# gitlab-ctl status can return nonzero when a service is down. Check its actual output.
docker exec "$ce" gitlab-ctl status > "$2/services" || test -s "$2/services"
grep -q '^run: postgresql:' "$2/services"
[[ $(grep -c '^run:' "$2/services") == 1 ]]
for service in nginx sshd gitlab-kas gitlab-workhorse puma registry sidekiq gitaly redis; do
    grep -q "^down: $service:" "$2/services"
done
sessions=$(docker exec "$ce" gitlab-psql -XAtc "SELECT count(*) FROM pg_stat_activity
    WHERE pid <> pg_backend_pid() AND backend_type = 'client backend'
    AND datname IN ('gitlabhq_production', 'registry')")
[[ $sessions == 0 ]]
if curl -qs --noproxy '*' --max-time 2 http://127.0.0.1:3457/users/sign_in -o /dev/null; then
    echo 'CE still answers on its private port' >&2
    exit 1
fi
cat "$2/queues"
# A fixed random restrict key for these two reads keeps pg_dump 18 deterministic.
# Neither the key nor any dump data leave the container.
docker exec -i "$ce" bash -seu > "$2/watermark" <<'HASH'
set -o pipefail
key=$(openssl rand -hex 32)
fingerprint() {
    for db in gitlabhq_production registry; do
        printf '%s ' "$db"
        runuser -u gitlab-psql -- /opt/gitlab/embedded/bin/pg_dump -h /var/opt/gitlab/postgresql \
            --lock-wait-timeout=5s --restrict-key="$key" -d "$db" | sha256sum
    done
    printf 'storage '
    local paths=(git-data/repositories gitlab-rails/shared gitlab-rails/uploads redis/dump.rdb)
    if [[ -d /var/opt/gitlab/gitlab-ci/builds ]]; then paths+=(gitlab-ci/builds); fi
    tar -C /var/opt/gitlab --sort=name -cf - "${paths[@]}" | sha256sum
}
first=$(fingerprint)
second=$(fingerprint)
[[ $first == "$second" ]] || { echo 'State changed after drain' >&2; exit 1; }
printf '%s\n' "$first"
HASH
sha256sum "$2/watermark"
