# shellcheck shell=bash
# All target data and credentials belong to a disposable loopback CE installation.
set -euo pipefail
umask 077
: "${CE_REVERSE_CONTAINER:?}" "${CE_REVERSE_URL:?}" "${FBASE:?}" "${E7_LABEL:?}" "${CHECKPOINT:?}"
[[ $CE_REVERSE_URL =~ ^http://127\.0\.0\.1:[0-9]+$ && $E7_LABEL =~ ^e7[a-f0-9]{8}$ ]]
[[ $FBASE =~ ^/[a-zA-Z0-9._/-]+$ && -O $FBASE && ! -L $FBASE && $(stat -c '%a' "$FBASE") == 700 ]]
export MAP=$FBASE/map.json CE_REVERSE_CREDS=$FBASE/creds.json
export PGOPTIONS='-c default_transaction_read_only=on'
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost

source_sql() { psql -XqAt -v ON_ERROR_STOP=1 "$@"; }
source "$(dirname "${BASH_SOURCE[0]}")/schema.sh"
target_sql() {
    docker exec -i "$CE_REVERSE_CONTAINER" gitlab-psql -XqAt -v ON_ERROR_STOP=1 -d gitlabhq_production "$@"
}
api() {
    local role=$1 method=$2 path=$3
    shift 3
    [[ $role =~ ^(admin|owner|developer|reporter|outsider)$ ]]
    curl -qfsS --noproxy '*' --max-time 60 --header "@$FBASE/$role.hdr" \
        --request "$method" "$CE_REVERSE_URL/api/v4/$path" "$@"
}
role_of() {
    jq -er --arg username "$1" 'to_entries[] | select(.value.username==$username) | .key' "$CE_REVERSE_CREDS"
}
project_id() { jq -er --arg id "$1" '.projects[$id].id' "$MAP"; }
as_git() {
    LFS_USER=$(jq -er --arg role "$1" '.[$role].username' "$CE_REVERSE_CREDS")
    LFS_TOKEN=$(jq -er --arg role "$1" '.[$role].token' "$CE_REVERSE_CREDS")
    export LFS_USER LFS_TOKEN GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="credential.$CE_REVERSE_URL.helper"
    export GIT_CONFIG_VALUE_0='!f() { if [ "$1" = get ]; then printf "username=%s\npassword=%s\n" "$LFS_USER" "$LFS_TOKEN"; fi; }; f'
}
