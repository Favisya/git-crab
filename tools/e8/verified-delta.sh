#!/usr/bin/env bash
# Apply one final, complete head/tag snapshot to an unpublished lab target.
set -euo pipefail
umask 077
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0
: "${FORGE_BIN:?}" "${FORGE_REPOS:?}" "${DATABASE_URL:?}"
[[ $# == 5 ]] || { echo 'Usage: verified-delta.sh OWNER PROJECT_ID FIRST.git FINAL_DIR NEW_DIR' >&2; exit 2; }
owner=$1 id=$2 first=$3 final=$4 out=$5
[[ $owner =~ ^[a-zA-Z0-9_-]+$ && $id =~ ^[1-9][0-9]*$ ]]
[[ $first == /* && $final == /* && $out == /* ]]
mkdir -m 700 "$out"
(cd "$final" && sha256sum --check SHA256SUMS)
# Do not link the target to a mutable source object store.
git clone --quiet --mirror --no-local "$first" "$out/final.git"
git -C "$out/final.git" fetch --no-tags --prune "$final/final.bundle" \
    '+refs/heads/*:refs/heads/*' '+refs/tags/*:refs/tags/*'
git -C "$out/final.git" for-each-ref --format='%(objectname) %(refname)' refs/heads refs/tags | cmp "$final/refs" -
git -C "$out/final.git" symbolic-ref HEAD | cmp "$final/head" -
git -C "$out/final.git" fsck --full --no-dangling
"$FORGE_BIN" import-accounts --source-instance e8 --source "$final/accounts"
"$FORGE_BIN" import-ssh-keys --source-instance e8 --source "$final/keys"
cli=("$FORGE_BIN" import-repository --owner "$owner" --name handover
    --preserve-source-instance e8 --preserve-source-project-id "$id"
    --source-project "$id" --protected-branches "$final/branches")
"${cli[@]}" --source "$first" --dry-run > "$out/old.json"
"${cli[@]}" --source "$out/final.git" --dry-run > "$out/plan.json"
old=$(jq -er .snapshot_sha256 "$out/old.json")
pin=$(jq -er .snapshot_sha256 "$out/plan.json")
[[ $pin != "$old" ]]
if "${cli[@]}" --source "$out/final.git" --expect-snapshot "$old" > "$out/stale" 2>&1; then
    echo 'Stale snapshot accepted' >&2
    exit 1
fi
grep -q 'differ from the expected snapshot' "$out/stale"
"${cli[@]}" --source "$out/final.git" --expect-snapshot "$pin" > "$out/applied.json"
"${cli[@]}" --verify-target --expect-snapshot "$pin" > "$out/verified.json"
jq -e --arg pin "$pin" --argjson id "$id" \
    '.action == "verified" and .snapshot_sha256 == $pin and .project_id == $id' "$out/verified.json"
