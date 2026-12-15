#!/usr/bin/env bash
# Read the fenced Redis copy on a private socket. Never run Sidekiq on the copy.
set -euo pipefail
umask 077
checkpoint=${E8_CHECKPOINT:?}
queues=${1:?private output directory}
mkdir -m 700 "$queues"
work=$(mktemp -d "${TMPDIR:-/tmp}/e8q.XXXXXXXX")
tar -xOf "$checkpoint/ce.tar" redis/dump.rdb > "$work/dump.rdb"
redis-server --port 0 --unixsocket "$work/redis.sock" --unixsocketperm 700 \
    --dir "$work" --save "" --appendonly no --logfile "$work/log" &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -f "$work"/{dump.rdb,redis.sock,log}; rmdir "$work"' EXIT
read_redis() { redis-cli -s "$work/redis.sock" -e --raw "$@"; }
for _ in {1..100}; do
    if [[ $(read_redis ping 2>/dev/null || true) == PONG ]]; then break; fi
    kill -0 "$pid"
    sleep .1
done
[[ $(read_redis ping) == PONG ]]
# zrange includes due times. Account for each job the supervisor requeued.
: > "$queues/ready"
read_redis smembers queues | LC_ALL=C sort > "$queues/names"
while read -r queue; do
    [[ -z $queue || $queue =~ ^[[:alnum:]_-]+$ ]]
    if [[ $(read_redis llen "queue:$queue") != 0 ]]; then
        read_redis lrange "queue:$queue" 0 -1 >> "$queues/ready"
    fi
done < "$queues/names"
for key in retry schedule; do
    read_redis zrange "$key" 0 -1 withscores > "$queues/$key.raw"
    expected=$(awk -v key="$key" '$1==key {getline; print $1}' "$checkpoint/fence/queues")
    [[ $(sha256sum < "$queues/$key.raw") == "$expected  -" ]]
    jq -Rsc 'split("\n")[:-1] | if .==[""] then [] else . end |
        . as $rows | range(0;length;2) as $i |
        {job:($rows[$i]|fromjson),due:($rows[$i+1]|tonumber)}' "$queues/$key.raw" > "$queues/$key"
done
# Keep the original payloads and schedule for recovery. No mapped job is dispatched.
# E8 disables outbound email. Mail retries stay held with their original JIDs.
jq -ne --slurpfile ready "$queues/ready" --slurpfile retry "$queues/retry" \
    --slurpfile schedule "$queues/schedule" --slurpfile counts "$checkpoint/queue" \
    --slurpfile ci "$queues/../pipelines" '
    # These are expiring read caches. Only accept keys for the exact project,
    # actor, ref and commit in the verified pipeline export. Forge reads Git.
    def ci_preview($job):
        ($ci | length) == 22 and $job.queue == "default" and
        all($ci[];
            .ref=="main" and (.sha | test("^[0-9a-f]{40}$")) and
            (.project_id>0 and .user_id>0) and
            ($job.args == ["Ci::PipelineCreation::FindPipelineInputsService",
                "\(.project_id)|\(.user_id)|web|main",.sha] or
             $job.args == ["Ci::ListConfigVariablesService",
                "\(.project_id)-\(.user_id)",.sha,"main"]));
    # These three CE cron workers have no arguments. Their eligible sets
    # are empty only after the instance-wide SQL check in forward-ci.sh.
    def idle_build_cleanup:
        (.class == "Ci::StuckBuilds::DropCancelingWorker" or
         .class == "Ci::StuckBuilds::DropRunningWorker" or
         .class == "Ci::StuckBuilds::DropScheduledWorker") and
        .queue == "default" and .args == [] and ($ci|length)==22 and
        all($ci[]; .status=="success" and (.jobs|length)==2 and
            all(.jobs[]; .status=="success" and .retried==false and .when=="on_success"));
    def disposition($job):
        if .class == "Ci::ArchiveTraceWorker" then "archive_trace"
        elif .class == "ReactiveCaching::LowUrgencyWorker" and ci_preview($job) then "ci_preview_cache"
        elif .class == "AuthorizedProjectUpdate::UserRefreshFromReplicaWorker" or
             .class == "UpdateHighestRoleWorker" then "check_grants"
        elif .class == "Ci::DailyBuildGroupReportResultsWorker" or
             .class == "Ci::JobToken::LogAuthorizationWorker" or
             idle_build_cleanup or
             .class == "FlushCounterIncrementsWorker" or
             .class == "UpdateProjectStatisticsWorker" or
             .class == "Namespaces::RootStatisticsWorker" then "ce_maintenance"
        elif (.class | startswith("TodosDestroyer::")) and
             (["ConfidentialIssueWorker","EntityLeaveWorker","PrivateFeaturesWorker","ProjectPrivateWorker"] |
               index($job.class | split("::")[-1])) != null then "ce_todo_cleanup"
        else error("unmapped scheduled worker") end;
    select($counts[0].pending_authz_events==0 and $counts[0].ready==($ready|length) and
        $counts[0].retry==($retry|length) and $counts[0].schedule==($schedule|length)) |
    select(($ready|length)<=2 and ($ready|length)==($counts[0].idle_authz_poller // 0) and
        all($ready[]; .queue=="default" and .class=="Authz::ProjectAuthorizations::RefreshWorker" and .args==[1])) |
    select(all($retry[].job; .class=="ActiveJob::QueueAdapters::SidekiqAdapter::JobWrapper" and
        .args[0].job_class=="ActionMailer::MailDeliveryJob")) |
    ([$ready[], $retry[].job, $schedule[].job] | map(.jid)) as $ids |
    select(all($ids[]; type=="string" and length>0) and ($ids|unique|length)==($ids|length)) |
    [$schedule[].job | disposition(.)] as $mapped |
    [$schedule[].job | select(.class=="Ci::ArchiveTraceWorker") | .args[0]] as $pending |
    [$ci[].jobs[] | select(all(.artifacts[]; .type != 3)) | .id] as $unarchived |
    select(($unarchived | sort)==($pending | sort)) |
    {ready:($ready|length),mail_retries_held:($retry|length),scheduled:($schedule|length),
     classes:($mapped|group_by(.)|map({key:.[0],value:length})|from_entries),
     unarchived:($unarchived|length),unique_ids:($ids|length)}'
