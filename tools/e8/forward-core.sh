# shellcheck shell=bash
# Shared by the SQL probe and the isolated CE conversion.
owner=$(jq -er .owner.username "$E7_CE_CREDS")
"$FORGE_BIN" import-accounts --source "$source/accounts" --source-instance "$E7_LABEL" > "$work/users.tsv"
[[ $(wc -l < "$work/users.tsv") == 4 ]]
for _ in 1 2; do
    "$FORGE_BIN" import-ssh-keys --source-instance "$E7_LABEL" --source "$source/keys"
done
jq -r '[.user_id, ("SHA256:" + (.fingerprint_sha256|rtrimstr("=")))] | @tsv' "$source/keys" |
    LC_ALL=C sort > "$work/expected-keys"
psql -XAt -F $'\t' -v ON_ERROR_STOP=1 -c 'SELECT a.source_user, k.fingerprint
    FROM ssh_keys k LEFT JOIN gitlab_account_imports a USING (username)' | LC_ALL=C sort > "$work/actual-keys"
cmp "$work/expected-keys" "$work/actual-keys" >&2
for name in git ci registry ui; do
    project=$(jq -er --arg name "$name" '.projects[$name]' "$manifest")
    path=$(awk -v id="$project" '$1==id {print $2}' "$source/repositories")
    [[ $path =~ ^@hashed/[0-9a-f]{2}/[0-9a-f]{2}/[0-9a-f]{64}$ ]]
    repo=git-data/repositories/$path.git
    tar -xf "$dir/ce.tar" -C "$work" --no-same-owner "$repo"
    command=("$FORGE_BIN" import-repository --owner "$owner" --name "$E7_LABEL-$name"
        --source-project "$project" --protected-branches "$source/branches-$project"
        --preserve-source-instance "$E7_LABEL" --preserve-source-project-id "$project")
    "${command[@]}" --source "$work/$repo" --dry-run > "$work/$name.json"
    digest=$(jq -er .snapshot_sha256 "$work/$name.json")
    "${command[@]}" --source "$work/$repo" --expect-snapshot "$digest" > /dev/null
    for _ in 1 2; do
        "$FORGE_BIN" import-project-members --owner "$owner" --name "$E7_LABEL-$name" \
            --source-project "$project" --source "$source/members" --users "$work/users.tsv" >&2
    done
    "${command[@]}" --verify-target --expect-snapshot "$digest" >/dev/null
done
psql -XAt -F $'\t' -v ON_ERROR_STOP=1 -c 'SELECT api_id,actor,greatest(direct_level,group_level)
    FROM project_membership ORDER BY api_id,actor COLLATE "C"' > "$work/grants"
cmp "$source/grants" "$work/grants" >&2
[[ $(wc -l < "$work/grants") == 8 && $(wc -l < "$work/actual-keys") == 3 ]]
branches=$(cat "$source"/branches-* | wc -l)
[[ $branches == 4 ]]
# Retry the import to detect duplicated lifecycle events.
project=$(jq -er '.projects.ui' "$manifest")
for _ in 1 2; do
    "$FORGE_BIN" import-issues --owner "$owner" --name "$E7_LABEL-ui" --source-project "$project" \
      --source "$source/issues" --users "$work/users.tsv" > "$work/import.json"
done
