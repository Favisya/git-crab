# shellcheck shell=bash
# Source in the resume driver, after selecting a fresh run directory. Keep both
# targets and their storage under the converter's lifecycle, outside this bridge.
source tools/e7/phases.sh
source tools/e7/edge.sh

e8_bridge_start() {
    local file
    [[ $E8_REPLAY == 1 && $E7_LABEL =~ ^e7[a-f0-9]{8}$ && -z ${e8_bridge_root:-} ]] || return 1
    [[ $E7_RUN =~ ^/[a-zA-Z0-9._/-]+$ && -d $E7_RUN/ce && -d $E7_RUN/forge ]] || return 1
    for file in "$E7_RUN"/{ca.key,ca.crt,monitor,ssh.id,{ce,forge}/{proxy.pid,tcp.pid,network.sock}}; do
        [[ ! -e $file && ! -L $file ]] || return 1
    done
    [[ $E8_DISPOSABLE_CE_ID =~ ^[0-9a-f]{64}$ && $E8_CE_HTTP_PORT =~ ^[0-9]+$ ]] || return 1
    [[ $(docker inspect -f '{{.Id}}' "$E7_CE_CONTAINER") == "$E8_DISPOSABLE_CE_ID" &&
       $(docker port "$E8_DISPOSABLE_CE_ID" 8080/tcp) == "127.0.0.1:$E8_CE_HTTP_PORT" ]] || return 1
    umask 077
    export E7_CE_CONTAINER=$E8_DISPOSABLE_CE_ID E7_SSH_CONTAINER=e8-ssh-$E7_LABEL-$BASHPID
    export E7_CE_BASE=https://127.0.0.1:18446 E7_FORGE_BASE=https://127.0.0.1:18447
    export E7_KEY=$E7_RUN/ca.key E7_CA=$E7_RUN/ca.crt E7_MONITOR=$E7_RUN/monitor
    export E8_FORGE_HTTP_PORT=${E8_FORGE_HTTP_PORT:-18558} E8_CE_SSH_PORT=18455 E8_FORGE_SSH_PORT=18451
    export E8_CE_REGISTRY_PORT=${E8_CE_REGISTRY_PORT:-18567} E8_FORGE_REGISTRY_PORT=${E8_FORGE_REGISTRY_PORT:-18568}
    export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
    edge_prepare || return 1
    e8_bridge_root=$E7_RUN
    e8_bridge_id=$(bash tools/e7/git-ssh.sh) || return 1
    [[ $e8_bridge_id =~ ^[0-9a-f]{64}$ ]] || return 1
    echo "$e8_bridge_id" > "$E7_RUN/ssh.id"
    edge_start
}

e8_bridge_stop() {
    local side
    [[ -n ${e8_bridge_root:-} ]] || return 0
    for side in ce forge; do
        stop_child "$e8_bridge_root/$side/proxy.pid"
        stop_child "$e8_bridge_root/$side/tcp.pid"
    done
    if [[ ${e8_bridge_id:-} =~ ^[0-9a-f]{64}$ ]]; then
        docker stop "$e8_bridge_id" >/dev/null || return 1
        : > "$e8_bridge_root/ssh.id"
    fi
    e8_bridge_id=
    e8_bridge_root=
}
