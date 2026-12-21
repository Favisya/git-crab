#!/usr/bin/env bash
# Run after creating the MR on an isolated CE destination. The input is a
# read-only copy of Forge and the matching repositories from the same fence.
source "$(dirname "$0")/env.sh"
shopt -s inherit_errexit
[[ $# == 0 || ( $# == 1 && $1 == export ) ]]
mapping=$(jq -ce 'select(.source and .iid>0 and .target>0 and .project_id>0) | {source,iid,target,project_id}' "$FBASE/review-map")
source=$(source_sql -v mr="$(jq -er .source <<<"$mapping")" <<'SQL'
SET TIME ZONE 'UTC';
SELECT json_build_object('uuid',r.project_id,'source',r.id,'iid',r.iid,
    'source_branch',r.source_branch,'target_branch',r.target_branch,
    'versions',(SELECT json_agg(v ORDER BY v.created_at,v.id) FROM review_diff_versions v WHERE v.review_id=r.id))
FROM reviews r WHERE r.id=:'mr'::uuid
  AND NOT EXISTS (SELECT FROM review_sources s WHERE s.review_id=r.id)
  AND NOT EXISTS (SELECT FROM review_diff_versions v JOIN gitlab_review_external_diffs d ON d.version_id=v.id
                  WHERE v.review_id=r.id);
SQL
)
manifest=$(jq -ce --argjson m "$mapping" --slurpfile map "$MAP" '
    $map[0].projects[.uuid] as $p |
    select(.source==$m.source and .iid==$m.iid and $p.id==$m.project_id and (.versions|length)>=2) |
    . + $m + {path:$p.path}' <<<"$source")
repo="$FBASE/repos/$(jq -er .uuid <<<"$manifest").git"
review=$(jq -er .source <<<"$manifest")
prefix="refs/forge/review-diffs/$review"
# Compare both ways. A missing SQL row must not silently truncate the history.
expected=$(jq -r --arg prefix "$prefix" '.versions[] |
    "\(.head_commit_sha) \($prefix)/\(.event_id)/head", "\(.start_commit_sha) \($prefix)/\(.event_id)/start"' \
    <<<"$manifest" | LC_ALL=C sort)
actual=$(git --git-dir="$repo" for-each-ref --format='%(objectname) %(refname)' "$prefix/" | LC_ALL=C sort)
[[ $expected == "$actual" ]] || { echo "Forge review refs do not match SQL" >&2; exit 1; }
commits=$(jq -r '.versions[] | [.base_commit_sha,.start_commit_sha,.head_commit_sha] | @tsv' <<<"$manifest" |
    while read -r base start head; do
        [[ $base =~ ^[0-9a-f]{40}$ && $start =~ ^[0-9a-f]{40}$ && $head =~ ^[0-9a-f]{40}$ ]]
        [[ $(git --git-dir="$repo" merge-base "$start" "$head") == "$base" ]]
        git --git-dir="$repo" diff --no-ext-diff --no-textconv "$base" "$head" -- >/dev/null
        git --git-dir="$repo" rev-list --topo-order "$base..$head" -- | jq -Rsc 'split("\n")[:-1]'
    done | jq -sc .)
manifest=$(jq -ce --argjson commits "$commits" '. + {commits:$commits}' <<<"$manifest")
if [[ ${1:-} == export ]]; then
    printf '%s\n' "$manifest"
else
    [[ $(<"$FBASE/version") == "1-$E7_LABEL" ]]
    [[ $(docker port "$CE_REVERSE_CONTAINER" 8080/tcp) == "${CE_REVERSE_URL#http://}" ]]
    [[ $(docker inspect "$CE_REVERSE_CONTAINER" -f '{{.Image}}') == sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831 ]]
    jq -e --arg label "$E7_LABEL" --slurpfile users "$CE_REVERSE_CREDS" \
        '.path == ($users[0].owner.username + "/" + $label + "-git")' <<<"$manifest" >/dev/null
    docker exec -i -e "E8_VERSIONS=$manifest" "$CE_REVERSE_CONTAINER" gitlab-rails runner - < "$(dirname "$0")/../../ce/migration/versions.rb"
fi
