#!/usr/bin/env bash
# First installation on a host with one existing Caddy container.
set -Eeuo pipefail
umask 077
finish() {
    local rc=$?
    if (( rc )); then
        set +e
        echo "Installation stopped during $phase (exit $rc). Check the private install log on the host." >&3
        if $changed; then
            if cat "$work/original" > "$file" && reload; then
                echo 'Previous Caddy configuration restored.' >&3
            else
                echo 'Manual Caddy recovery required. The original file is in the install directory.' >&3
                exit 1
            fi
        fi
        if $attached; then docker network disconnect gitcrab_edge "$proxy"; fi
    fi
}

reload() {
    docker exec "$proxy" caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile
}

ready() {
    local sha
    sha=$(curl -fsS --noproxy '*' --max-time 8 -o "$work/ready" -w '%header{x-gitcrab-revision}' \
        "$@") || return 1
    [[ $sha == "$revision" ]] && jq -e '.database == true and .storage == true' "$work/ready"
}

check_proxy() {
    docker inspect "$proxy" | jq -e '.[0] | (.Config.Image | test("(^|/)caddy[:@]")) and
        ([.Config.Env[] | select(test("^(http|all)_proxy=.+";"i"))] | length == 0)' >/dev/null
    file=$(docker inspect "$proxy" | jq -er '.[0].Mounts[] |
        select(.Type=="bind" and .Destination=="/etc/caddy/Caddyfile") | .Source')
    [[ -f $file && ! -L $file ]]
    cp "$file" "$work/original"
    docker exec "$proxy" caddy adapt --config /etc/caddy/Caddyfile --adapter caddyfile | jq -S . > "$work/expected"
    docker exec "$proxy" wget -Y off -qO- http://127.0.0.1:2019/config/ | jq -S . > "$work/live"
    cmp "$work/expected" "$work/live"
    jq -e --arg domain "$domain" '
        [.. | objects | .host? // empty | .[]] as $hosts |
        ($hosts | length > 0) and all($hosts[]; . != $domain and (contains("*")|not))' "$work/live"
    cat "$work/original" > "$work/proposed"
    printf '\n%s {\n\treverse_proxy gitcrab-web:3030\n}\n' "$domain" >> "$work/proposed"
    docker exec -i "$proxy" caddy validate --config - --adapter caddyfile < "$work/proposed"
}

route() {
    # Preserve the inode of the read-only bind mount. Do not overwrite concurrent edits.
    cmp "$file" "$work/original"
    docker exec "$proxy" wget -Y off -qO- http://127.0.0.1:2019/config/ | jq -S . | cmp - "$work/live"
    changed=true
    cat "$work/proposed" > "$file"
    reload
}

# The isolated proxy test sources these functions.
if [[ -n ${BASH_SOURCE[0]:-} && ${BASH_SOURCE[0]} != "$0" ]]; then return 0; fi

revision=${1:-} digest=${2:-} domain=${3:-}
[[ $# == 3 && $revision =~ ^[0-9a-f]{40}$ && $digest =~ ^sha256:[0-9a-f]{64}$ ]] || exit 64
[[ $domain =~ ^[a-z0-9][a-z0-9.-]*\.[a-z]{2,}$ && $domain != *..* ]] || exit 64
[[ $EUID == 0 ]] || exit 1

root=/var/lib/gitcrab-deploy
release=$root/initial
config=/etc/gitcrab/host.env
entry=/usr/local/sbin/gitcrab-deploy
image=ruthercode/gitcrab@$digest
work=$(mktemp -d /var/tmp/gitcrab-install.XXXXXXXX)
# Diagnostics, proxy configuration and addresses stay on the host.
exec 3>&1 >"$work/install.log" 2>&1
phase=preflight
attached=false
changed=false
trap finish EXIT
trap 'exit 1' HUP TERM
trap 'echo "Failure at line $LINENO" >&2; echo "Installer line $LINENO failed." >&3' ERR

for command in curl jq openssl git docker ss flock; do command -v "$command"; done
exec 8>/run/gitcrab-install.lock
flock -n 8
for path in "$root" /etc/gitcrab "$entry" /opt/gitcrab/ce-web; do
    [[ ! -e $path && ! -L $path ]]
done
names=$(docker ps -a --format '{{.Names}}' && docker volume ls --format '{{.Name}}' && docker network ls --format '{{.Name}}')
if grep -Eiq '^gitcrab($|[-_])' <<<"$names"; then echo 'Existing GitCrab resources detected.' >&3; exit 1; fi
listeners=$(ss -H -ltn 'sport = :3030')
[[ -z $listeners ]]
(( $(awk '/^MemAvailable:/ {print $2}' /proc/meminfo) >= 1048576 ))
(( $(df -Pk / | awk 'NR==2 {print $4}') >= 4194304 ))
phase='existing proxy validation'
proxy=$(docker ps --filter publish=443/tcp -q)
[[ $proxy =~ ^[a-f0-9]{12}$ ]]
check_proxy
echo 'Verified the existing proxy and host capacity.' >&3

phase='downloading deployment configuration and images'
# Sparse checkout keeps the Compose configuration and upgrade command only.
git clone -q --depth 1 --filter=blob:none --no-checkout https://github.com/git-rust/git-crab.git "$work/checkout"
cd "$work/checkout"
git fetch -q --depth 1 --filter=blob:none origin "$revision"
git sparse-checkout set --no-cone /compose.host.yaml /compose.hub.yaml /deploy/gitcrab-deploy
git checkout -q --detach "$revision"
[[ $(git rev-parse HEAD) == "$revision" ]]
docker pull "$image"
[[ $(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image") == "$revision" ]]
printf 'GITCRAB_REVISION=%s\nGITCRAB_DIGEST=%s\n' "$revision" "$digest" > revision.env
printf 'GITCRAB_DB_PASSWORD=%s\nGITCRAB_DOMAIN=%s\n' "$(openssl rand -hex 32)" "$domain" > "$work/host.env"
grep -Eq '^GITCRAB_DB_PASSWORD=[a-f0-9]{64}$' "$work/host.env"
compose=(docker compose --env-file "$work/host.env" --env-file revision.env -p gitcrab -f compose.host.yaml)
"${compose[@]}" config --format json | jq -e --arg image "$image" '
    (.services | keys) == ["db","gitcrab-web"] and all(.services[]; .build == null) and
    .services.db.ports == null and .services.db.mem_limit == "335544320" and
    (.services["gitcrab-web"] | .image == $image and .mem_limit == "536870912" and
        (.ports|length) == 1 and .ports[0].host_ip == "127.0.0.1" and .ports[0].published == "3030")'
"${compose[@]}" pull db

phase='starting isolated GitCrab'
mkdir -m 700 /etc/gitcrab "$root"
mv "$work/host.env" "$config"
mv "$work/checkout" "$release"
cd "$release"
install -o root -g root -m 0755 deploy/gitcrab-deploy "$entry"
compose=(docker compose --env-file "$config" --env-file revision.env -p gitcrab -f compose.host.yaml)
"${compose[@]}" up -d --no-build --pull never --wait --wait-timeout 180
ready http://127.0.0.1:3030/health/ready
# Leave new account creation to the operator on a fresh public instance.
"${compose[@]}" exec -T db psql -XqAt -U gitcrab -d gitcrab -v ON_ERROR_STOP=1 \
    -c 'UPDATE instance_settings SET signup_enabled=false WHERE singleton RETURNING signup_enabled' | grep -Fx f
curl -fsS --noproxy '*' --max-time 8 http://127.0.0.1:3030/users/sign_in > "$work/login"
grep -q 'data-testid="login-page"' "$work/login"
ln -s "$release" "$root/current"
echo "Local readiness, storage, database and sign-in passed for $revision." >&3

phase='proxy routing'
docker network connect gitcrab_edge "$proxy"
attached=true
docker exec "$proxy" wget -Y off -T 8 -qO- http://gitcrab-web:3030/health/ready | jq -e '.database and .storage'
route
phase='TLS and HTTPS verification'
for attempt in {1..30}; do
    if ready --resolve "$domain:443:127.0.0.1" "https://$domain/health/ready"; then
        echo 'The existing proxy served the expected release over HTTPS.' >&3
        docker stats --no-stream --format '{{.MemUsage}} {{.CPUPerc}}' "$("${compose[@]}" ps -q gitcrab-web)" "$("${compose[@]}" ps -q db)" >&3
        exit 0
    fi
    sleep 4
done
exit 1
