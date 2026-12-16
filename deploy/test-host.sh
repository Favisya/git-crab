#!/usr/bin/env bash
# Render the settings without starting services or reading host credentials.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
export GITCRAB_DOMAIN=code.example.test GITCRAB_REVISION=testing GITCRAB_HTTP_PORT=13030
export FORGE_DB_PASSWORD=fixture
unset COMPOSE_PROFILES
compose=(docker compose --env-file /dev/null -p gitcrab -f compose.native.yaml -f compose.host.yaml)
for profile in external https; do
    options=()
    if [[ $profile == https ]]; then options=(--profile https); fi
    "${compose[@]}" "${options[@]}" config --format json | jq -e --arg profile "$profile" '
        .services as $s |
        ($s.db.ports == null) and
        ($s.app.ports | length == 1) and
        ($s.app.ports[0] | .host_ip == "127.0.0.1" and .published == "13030" and .target == 3030) and
        ($s.app.environment | .FORGE_PUBLIC_URL == "https://code.example.test" and
            .FORGE_SSH_LISTEN == null and .FORGE_SSH_PUBLIC_PORT == null) and
        ($s.app.healthcheck.test[-1] == "http://127.0.0.1:3030/health/ready") and
        ($s.app.image == "gitcrab:testing") and
        (if $profile == "https" then
            ([$s.proxy.ports[].published] | sort) == ["443", "80"] and
            any($s.proxy.volumes[]; (.source | endswith("/deploy/Caddyfile.host")) and .read_only)
         else $s.proxy == null end)' >/dev/null
done
for invalid in main '../bad' 'deadbeef' '11111111111111111111111111111111111111111'; do
    code=0
    printf '%s\n' "$invalid" | bash deploy/gitcrab-deploy 2>/dev/null || code=$?
    [[ $code == 64 ]]
done
echo 'Verified the host and HTTPS configurations and rejected invalid revisions.'
