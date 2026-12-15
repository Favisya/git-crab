#!/usr/bin/env bash
# Read the same synthetic project before and after the switch. No credentials in argv.
set -euo pipefail
umask 077
: "${E7_RUN:?}" "${E7_CE_CREDS:?}" "${E7_CA:?}" "${E7_KEY:?}"
[[ $# == 1 && ( $1 == ce || $1 == forge ) && $E7_RUN =~ ^/[a-zA-Z0-9._/-]+$ ]]
base=https://127.0.0.1:18446
source_dir=$E7_RUN/ce
side=$E7_RUN/$1
name=$(jq -er .username "$E7_CE_CREDS")
id=$(jq -er .id "$source_dir/project")
[[ $name =~ ^[a-zA-Z0-9_-]+$ && $id =~ ^[1-9][0-9]*$ ]]
repo=$name/handover
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 GIT_SSL_CAINFO=$E7_CA
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader
basic="Authorization: Basic $(printf '%s:%s' "$name" "$(<"$side/token")" | base64 -w0)"
export GIT_CONFIG_VALUE_0=$basic
export GIT_SSH_COMMAND="ssh -F /dev/null -i $source_dir/key -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o HostKeyAlgorithms=ssh-ed25519 -o GlobalKnownHostsFile=/dev/null -o UserKnownHostsFile=$source_dir/known -o ConnectTimeout=8"
for url in "ssh://git@127.0.0.1:18448/$repo.git" "$base/$repo.git"; do
    git ls-remote --heads --tags "$url" | tr '\t' ' ' | cmp "$source_dir/check/refs" -
done
unset GIT_CONFIG_VALUE_0 GIT_CONFIG_KEY_0 GIT_CONFIG_COUNT
get() {
    local expected=$1 path=$2 auth=$3 status
    shift 3
    status=$(curl -q -sS --noproxy '*' --cacert "$E7_CA" --max-time 30 --header @- \
        -o "$scratch/body" -w '%{response_code}' "$base$path" "$@" <<<"$auth")
    if [[ $status != "$expected" ]]; then
        echo "HTTP $status instead of $expected for $path" >&2
        exit 1
    fi
}
scratch=$(mktemp -d "$side/canary.XXXXXXXX")
trap 'rm -f "$scratch/body"; rmdir "$scratch"' EXIT
api=/api/v4/projects/$id
pat="PRIVATE-TOKEN: $(<"$side/token")"
get 200 "$api" "$pat"
jq -e --arg path "$repo" --argjson id "$id" \
   'select(.id==$id and .path_with_namespace==$path and .visibility=="private" and .default_branch=="main") |
    {id,path_with_namespace,visibility,default_branch}' "$scratch/body"
get 200 "$api/repository/files/delta.txt/raw?ref=main" "$pat"
printf 'Confirmed after first snapshot' | cmp - "$scratch/body"
get 404 "$api" ''
get 200 "/jwt/auth?service=container_registry&scope=repository:$repo:pull" "$basic"
jwt="Authorization: Bearer $(jq -er .token "$scratch/body")"
image=/v2/$repo
digest() { printf 'sha256:%s' "$(sha256sum < "$source_dir/$1" | cut -d' ' -f1)"; }
for ref in final "$(digest manifest)"; do
    get 200 "$image/manifests/$ref" "$jwt" -H 'Accept: application/vnd.oci.image.manifest.v1+json'
    cmp "$scratch/body" "$source_dir/manifest"
done
for file in config layer; do
    get 200 "$image/blobs/$(digest "$file")" "$jwt"
    cmp "$scratch/body" "$source_dir/$file"
done
get 401 "$image/manifests/final" ''
echo "OCI $(digest manifest)"
NODE_EXTRA_CA_CERTS=$E7_CA node tools/e8/callback.cjs "$side/oauth"
