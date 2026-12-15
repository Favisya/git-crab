#!/usr/bin/env bash
# Read the single-owner handover fixture from a fenced, hashed Omnibus repository.
set -euo pipefail
umask 077
: "${E7_CE_CONTAINER:?}"
[[ $# == 3 && $1 =~ ^[a-zA-Z0-9_-]+$ && $2 =~ ^[1-9][0-9]*$ && $3 == /* ]]
owner=$1 id=$2 out=$3
mkdir -m 700 "$out"
db() {
    docker exec -i "$E7_CE_CONTAINER" gitlab-psql -XqAt -v ON_ERROR_STOP=1 \
        -v "project_id=$id" -v "username=$owner" "$@"
}
disk=$(db -c "SELECT r.disk_path FROM project_repositories r
    JOIN projects p ON p.id=r.project_id JOIN namespaces n ON n.id=p.namespace_id
    JOIN users u ON n.owner_id=u.id
    WHERE p.id=$id AND p.path='handover' AND p.visibility_level=0 AND u.username='$owner'
    AND n.path=u.username AND NOT EXISTS (SELECT 1 FROM protected_tags WHERE project_id=p.id)")
[[ $disk =~ ^@hashed/[0-9a-f]{2}/[0-9a-f]{2}/[0-9a-f]{64}$ ]]
ce_git() {
    docker exec "$E7_CE_CONTAINER" runuser -u git -- /opt/gitlab/embedded/bin/git \
        --git-dir="/var/opt/gitlab/git-data/repositories/$disk.git" "$@"
}
db < scripts/export-accounts.sql > "$out/accounts"
db < scripts/export-account-ssh-keys.sql > "$out/keys"
db < scripts/export-project-protected-branches.sql > "$out/branches"
jq -se 'length == 1 and .[0].state == "active"' "$out/accounts" > /dev/null
jq -se 'length == 1 and .[0].name == "main"' "$out/branches" > /dev/null
test -s "$out/keys"
ce_git fsck --connectivity-only --no-dangling
ce_git for-each-ref --format='%(objectname) %(refname)' refs/heads refs/tags > "$out/refs"
ce_git symbolic-ref HEAD > "$out/head"
ce_git bundle create - --branches --tags > "$out/final.bundle"
(cd "$out" && sha256sum accounts branches head keys refs final.bundle > SHA256SUMS)
