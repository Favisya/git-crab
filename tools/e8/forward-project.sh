# shellcheck shell=bash
# CE 19.6.2 personal projects. Each extra data type comes from the same frozen SQL copy.
git_id=$(jq -er .projects.git "$manifest")
ui_id=$(jq -er .projects.ui "$manifest")
git_path=$(awk -v id="$git_id" '$1==id {print $2}' "$source/repositories")
git_target=(--owner "$owner" --name "$E7_LABEL-git")
git_scope=("${git_target[@]}" --source-project "$git_id" --users "$work/users.tsv")
source tools/e8/forward-group.sh
for name in git registry ui ci; do
    project=$(jq -er --arg name "$name" '.projects[$name]' "$manifest")
    mkdir -p "$source/$name"
    ce -c "SELECT json_build_object('id',p.id,'lfs_enabled',coalesce(p.lfs_enabled,n.lfs_enabled,true))
        FROM projects p JOIN namespaces n ON n.id=p.namespace_id WHERE p.id=$project AND p.path='$E7_LABEL-$name'" > "$source/$name/api"
    ce -c "SELECT row_to_json(f) FROM project_features f WHERE project_id=$project" > "$source/$name/project_feature.ndjson"
    "$FORGE_BIN" import-project-policies --owner "$owner" --name "$E7_LABEL-$name" --source-project "$project" \
        --source "$source/$name" --project-api "$source/$name/api" > "$work/$name-policy.json"
done
ce -c "SELECT to_jsonb(i) || jsonb_build_object('created_at',created_at AT TIME ZONE 'UTC',
        'updated_at',updated_at AT TIME ZONE 'UTC','state', CASE state_id WHEN 1 THEN 'opened' END)
    FROM issues i WHERE project_id=$git_id" > "$source/delivery"
"$FORGE_BIN" import-issues "${git_scope[@]}" --source "$source/delivery" > "$work/delivery.json"

ce -v project_id="$git_id" -f tools/e8/forward-reviews.sql > "$source/reviews"
ce -c "SELECT to_jsonb(r) || jsonb_build_object('created_at',created_at AT TIME ZONE 'UTC',
    'updated_at',updated_at AT TIME ZONE 'UTC') FROM releases r WHERE project_id=$git_id" > "$source/releases"
# The standalone importer also accepts older single-version rows without an inventory.
jq -es 'length==1 and (.[0] | (.inline_diff_ids|type=="array" and length>0)
    and .inline_diff_ids==[.inline_diffs[].id])' "$source/reviews" >/dev/null
"$FORGE_BIN" import-merge-requests "${git_scope[@]}" --source "$source/reviews" --inline-diffs > "$work/review.json"
"$FORGE_BIN" import-releases "${git_scope[@]}" --source "$source/releases" > "$work/releases.json"

ce -c "SELECT json_build_object('id',id,'project_id',project_id,'filename',split_part(path,'/',2),
    'secret',split_part(path,'/',1),'uploaded_by',uploaded_by_user_id,'sha256',checksum,'created_at',created_at AT TIME ZONE 'UTC')
    FROM uploads WHERE project_id=$git_id AND model_type='Project'" > "$source/attachments"
uploads=gitlab-rails/uploads/$git_path
tar -xf "$dir/ce.tar" -C "$work" --no-same-owner --exclude="$uploads/tmp" "$uploads"
"$FORGE_BIN" import-uploads "${git_scope[@]}" --source "$work/$uploads" --metadata "$source/attachments" > "$work/uploads.json"

ce -c "SELECT json_build_object('id',s.id,'disk_path',r.disk_path,'title',s.title,
        'author',u.username,'created',s.created_at AT TIME ZONE 'UTC','updated',s.updated_at AT TIME ZONE 'UTC')
    FROM snippets s JOIN snippet_repositories r ON r.snippet_id=s.id JOIN users u ON u.id=s.author_id
    WHERE s.project_id=$git_id AND s.visibility_level=0 AND NOT s.secret AND coalesce(s.description,'')=''" > "$source/snippet"
[[ $(wc -l < "$source/snippet") == 1 ]]
snippet=$(jq -er '.disk_path|select(test("^@snippets/[0-9a-f]{2}/[0-9a-f]{2}/[0-9a-f]{64}$"))' "$source/snippet")
for repo in "$git_path.wiki" "$snippet"; do
    tar -xf "$dir/ce.tar" -C "$work" --no-same-owner "git-data/repositories/$repo.git"
    git -C "$work/git-data/repositories/$repo.git" bundle create "$source/${repo##*/}.bundle" --branches
done
"$FORGE_BIN" import-wiki "${git_target[@]}" --feature "$source/git/project_feature.ndjson" \
    --source "$source/${git_path##*/}.wiki.bundle" > "$work/wiki.json"
"$FORGE_BIN" import-snippet --owner "$(jq -er .author "$source/snippet")" --project "$owner/$E7_LABEL-git" \
    --id "$(jq -er .id "$source/snippet")" --source "$source/${snippet##*/}.bundle" --visibility private \
    --title "$(jq -er .title "$source/snippet")" --created-at "$(jq -er .created "$source/snippet")" \
    --updated-at "$(jq -er .updated "$source/snippet")" > "$work/snippet.json"
source tools/e8/snippet-sequence.sh
restore_snippet_sequence ce target_db "$work/snippet-sequence.json"
source tools/e8/project-sequence.sh
restore_project_sequence ce ce target_db forge "$work/project-sequence"
restore_project_sequence ce ce target_db forge "$work/saved-view-sequence" saved-view
