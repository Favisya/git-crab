#!/usr/bin/env bash
# shellcheck shell=bash
# Separate, identical Registry services. CE contributes only its public signing certificate.
registry_configure() {
    local dir=$E7_RUN/$1/registry addr=127.0.0.1:$2 base=$3 issuer=$4
    [[ $base =~ ^https?://127\.0\.0\.1:[0-9]+$ && $2 =~ ^[0-9]+$ ]] || return 1
    mkdir -m 700 "$dir"
    if [[ $1 = ce ]]; then
        docker exec "$E7_CE_CONTAINER" cat /var/opt/gitlab/registry/gitlab-registry.crt > "$dir/issuer.crt"
    else
        openssl req -x509 -newkey rsa:2048 -sha256 -noenc -subj /CN="$issuer" -days 1 \
            -keyout "$dir/issuer.key" -out "$dir/issuer.crt" 2>"$dir/openssl.log"
    fi
    cat > "$dir/config.yml" <<EOF
version: 0.1
log:
  level: warn
database:
  enabled: false
storage:
  filesystem:
    rootdirectory: $dir/blobs
http:
  addr: $addr
  relativeurls: true
auth:
  token:
    realm: $base/jwt/auth
    service: container_registry
    issuer: $issuer
    rootcertbundle: $dir/issuer.crt
EOF
}

registry_serve() {
    local dir=$E7_RUN/$1/registry addr=127.0.0.1:$2 base=$3
    "$E7_REGISTRY_BIN" serve "$dir/config.yml" >"$dir/service.log" 2>&1 &
    local pid=$!
    echo "$pid" > "$E7_RUN/$1/registry.pid"
    for _ in {1..100}; do
        kill -0 "$pid" || return 1
        if curl -q --noproxy '*' -sI --max-time 1 "http://$addr/v2/" | grep -iq "realm=\"$base/jwt/auth\""; then return; fi
        sleep 0.1
    done
    echo 'registry challenge missing' >&2
    return 1
}

registry_launch() {
    registry_configure "$@"
    registry_serve "$@"
}

registry_check_binary() {
    local expected=70c58e8c38410925901a0121d23d5141d17684bafe453b891830bc8c100451a4
    if [[ $(sha256sum "$E7_REGISTRY_BIN") != "$expected "* ]]; then
        echo 'expected GitLab Registry v4.43.0-gitlab' >&2
        return 1
    fi
}

registry_start() {
    registry_check_binary
    registry_launch ce "${E7_CE_REGISTRY_PORT:-18453}" "$E7_CE_BASE" omnibus-gitlab-issuer
    registry_launch forge "${E7_FORGE_REGISTRY_PORT:-18454}" "$E7_FORGE_BASE" forge-e7
    export FORGE_REGISTRY_KEY_FILE=$E7_RUN/forge/registry/issuer.key
    export FORGE_REGISTRY_CERT_FILE=$E7_RUN/forge/registry/issuer.crt
    export FORGE_REGISTRY_ISSUER=forge-e7
    export FORGE_REGISTRY_PUBLIC_URL=$E7_FORGE_BASE
    export FORGE_REGISTRY_API_URL=http://127.0.0.1:${E7_FORGE_REGISTRY_API_PORT:-18457}
}

registry_stop() {
    local side pid
    for side in ce forge; do
        [[ -s $E7_RUN/$side/registry.pid ]] || continue
        read -r pid < "$E7_RUN/$side/registry.pid"
        [[ $pid =~ ^[0-9]+$ && -r /proc/$pid/cmdline ]] || continue
        grep -Fzxq "$E7_RUN/$side/registry/config.yml" "/proc/$pid/cmdline" || continue
        kill "$pid"
        wait "$pid" || true
    done
}
