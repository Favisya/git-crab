#!/usr/bin/env bash
# Force HTTP clients to use fresh Rails workers. Keep CE data and queue state.
source "$(dirname "$0")/env.sh"
[[ $(<"$FBASE/version") == "1-$E7_LABEL" ]]
[[ $(docker port "$CE_REVERSE_CONTAINER" 8080/tcp) == "${CE_REVERSE_URL#http://}" ]]
api admin GET version | jq -e '.version=="19.6.2" and .revision=="1d622aeef06"' >/dev/null
pid() { docker exec "$CE_REVERSE_CONTAINER" gitlab-ctl status puma | sed -n 's/^run: puma: (pid \([0-9]*\)).*/\1/p'; }
before=$(pid)
[[ $before =~ ^[0-9]+$ ]]
start=$(date +%s%3N)
# The service supervisor may finish draining after gitlab-ctl returns.
case ${1:-before} in
    before) receipt=restart.json ;;
    after) receipt=post-restart.json ;;
    *) exit 2 ;;
esac
docker exec "$CE_REVERSE_CONTAINER" gitlab-ctl restart puma >&2 || echo 'Waiting for a new Puma process' >&2
for i in {1..120}; do
    if api owner GET user 2>/dev/null |jq -e --slurpfile c "$CE_REVERSE_CREDS" '.id==$c[0].owner.id' >/dev/null; then
        after=$(pid)
        [[ $after =~ ^[0-9]+$ && $after != "$before" ]] || { sleep 2; continue; }
        jq -n --argjson before "$before" --argjson after "$after" --argjson ms "$(( $(date +%s%3N) - start ))" \
           '{before:$before,after:$after,elapsed_ms:$ms}' >"$FBASE/$receipt"
        exit 0
    fi
    sleep 2
done
exit 1
