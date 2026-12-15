#!/usr/bin/env bash
# Exercise Basic Transfer over the paired TLS edge, preserving the imported commit on replay.
set -euo pipefail
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 GIT_SSL_CAINFO=$E7_CA
export GIT_AUTHOR_NAME='Fixture Owner' GIT_AUTHOR_EMAIL='owner@example.invalid'
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
export GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z'
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="credential.$E7_BASE.helper"
if [[ $E7_BASE == https:* ]]; then export GIT_CONFIG_COUNT=2 GIT_CONFIG_KEY_1=http.sslCAInfo GIT_CONFIG_VALUE_1=$E7_CA; fi
export GIT_CONFIG_VALUE_0='!f() { if [ "$1" = get ]; then printf "username=%s\npassword=%s\n" "$LFS_USER" "$LFS_TOKEN"; fi; }; f'
url=$E7_BASE/$(jq -er .owner.username "$E7_CREDS")/$E7_LABEL-registry.git
identity() {
    LFS_USER=$(jq -er --arg role "$1" '.[$role].username' "$E7_CREDS")
    LFS_TOKEN=$(jq -er --arg role "$1" '.[$role].token' "$E7_CREDS")
    export LFS_USER LFS_TOKEN
}
identity owner
seed=$E7_LABEL-lfs
if [[ ${E8_REPLAY:-} == 1 ]]; then
    git clone -q "$url" "$E7_ROOT/writer"
    [[ $(git -C "$E7_ROOT/writer" rev-parse HEAD) == "$(jq -er .supplemental.lfs.commit "$E7_ROOT/source.json")" ]]
    seed+=-b
else
    git init -qb main "$E7_ROOT/writer"
    git -C "$E7_ROOT/writer" remote add origin "$url"
fi
cd "$E7_ROOT/writer"
git lfs install --local
git lfs track '*.bin'
openssl dgst -shake256 -xoflen 65536 -binary <<<"$seed" > payload.bin
git add .gitattributes payload.bin
git commit -qm 'Add LFS payload'
digest=$(sha256sum < payload.bin | cut -d' ' -f1)
git show HEAD:payload.bin | grep -Fxq "oid sha256:$digest"
git push -q origin main
identity reporter
GIT_LFS_SKIP_SMUDGE=1 git clone -q "$url" "$E7_ROOT/reader"
git -C "$E7_ROOT/reader" lfs install --local
git -C "$E7_ROOT/reader" lfs pull
cmp payload.bin "$E7_ROOT/reader/payload.bin"
