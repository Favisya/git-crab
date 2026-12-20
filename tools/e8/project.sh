#!/usr/bin/env bash
# Paired semantic checks outside the steady-state timing interval.
set -euo pipefail
source tools/e8/exchange.sh
witness=$E7_ROOT/statuses
: > "$witness"
response=$E7_ROOT/response
git=$(<"$E7_ROOT/git/id")
ui=$(jq -er '.id' "$E7_ROOT/ui.json")
suffix= tag=v1 review=feature-01 protected=feature-02
if [[ ${E8_REPLAY:-} == 1 ]]; then
    suffix=-b tag=v2 review=feature-03 protected=feature-05
fi
case "$1" in
    issue_notes|issue_discussions|issue_reactions|issue_labels|issue_todos|graphql_notes|graphql_reactions|graphql_saved_views)
        NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/issue-activity.cjs "$1" ;;
    ci_schedules) NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/ci-schedules.cjs ;;
    personal_snippets) NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/personal-snippets.cjs ;;
    project_milestones) bash tools/e8/planning.sh "$1" "$git" ;;
    group_labels|group_milestones)
        cat "$E7_ROOT/$1.statuses" >> "$witness"
        [[ -s $E7_ROOT/$1.json ]]
        jq -e --arg kind "$1" 'select(.kind==$kind)' "$E7_ROOT/$1.json" > "$E7_ROOT/detail.json" ;;
    release_notes|release_links|release_download|environment_lifecycle)
        NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/project-delivery.cjs "$1" ;;
    pages_policy|pages_settings)
        NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/project-pages.cjs "$1" ;;
    administration) source tools/e8/administration.sh ;;
    credential_revocation) bash tools/e7/git.sh revoke ;;
    wiki)
        e8_api 201 owner POST "$git/wikis" --json "{\"title\":\"Guide$suffix\",\"content\":\"Review steps\"}"
        e8_api 200 reporter GET "$git/wikis/Guide$suffix"
        jq -e '.content=="Review steps" and .format=="markdown"' "$response" ;;
    snippets)
        e8_api 201 owner POST "$git/snippets" --json '{"title":"Example","visibility":"private","files":[{"file_path":"demo.txt","content":"example"}]}'
        id=$(jq -er '.id' "$response")
        if [[ ${E8_REPLAY:-} == 1 ]]; then
            case "$E7_SIDE" in
                ce) sequence=$FBASE/snippet-sequence.json ;;
                forge) sequence=$E8_OUTPUT/snippet-sequence.json ;;
                *) exit 1 ;;
            esac
            jq -e --argjson new "$id" '.last>=.id and .id>0 and $new>.last' "$sequence"
        fi
        e8_api 200 owner GET "$git/snippets/$id/raw"
        [[ $(<"$response") == example ]] ;;
    boards)
        e8_api 201 owner POST "$ui/boards" --json "{\"name\":\"Delivery$suffix\"}"
        e8_api 200 owner GET "$ui/boards"
        jq -e --arg name "Delivery$suffix" 'any(.[]; .name==$name and .id>0)' "$response" ;;
    search)
        e8_api 200 owner GET "$ui/search?scope=issues&search=$E7_LABEL"
        jq -e --arg label "$E7_LABEL" 'any(.[]; .title=="E7 work item "+$label)' "$response" ;;
    merge_request)
        e8_api 201 developer POST "$git/merge_requests" --json "{\"title\":\"Review$suffix\",\"source_branch\":\"$review\",\"target_branch\":\"main\"}"
        iid=$(jq -er '.iid' "$response")
        e8_api 201 owner POST "$git/merge_requests/$iid/notes" --json '{"body":"Please review"}'
        id=$(jq -er '.id' "$response")
        e8_api 200 developer GET "$git/merge_requests/$iid/notes/$id"
        jq -e '.body=="Please review" and .system==false' "$response" ;;
    release)
        e8_api 201 owner POST "$git/releases" --json "{\"tag_name\":\"$tag\",\"ref\":\"main\",\"description\":\"First\"}"
        e8_api 409 owner POST "$git/releases" --json "{\"tag_name\":\"$tag\",\"description\":\"Conflict\"}"
        e8_api 200 reporter GET "$git/releases/$tag"
        jq -e --arg sha "$(git -C "$E7_ROOT/git/repo" rev-parse main)" '.description=="First" and .commit.id==$sha' "$response" ;;
    membership)
        uid=$(jq -er .outsider.id "$E7_CREDS")
        e8_api 404 outsider GET "$git"
        e8_api 201 owner POST "$git/members" --json "{\"user_id\":$uid,\"access_level\":20}"
        e8_api 200 outsider GET "$git"
        jq -e --argjson git "$git" '.id==$git' "$response"
        e8_api 204 owner DELETE "$git/members/$uid"
        e8_api 404 outsider GET "$git" ;;
    revocation)
        uid=$(jq -er .outsider.id "$E7_CREDS")
        branches=$git/repository/branches
        ref=$E7_LABEL-granted$suffix
        blocked=$E7_LABEL-denied$suffix
        e8_api 200 owner GET "$branches/main"
        head=$(jq -er '.commit.id | select(test("^[0-9a-f]{40}$"))' "$response")
        e8_api 404 outsider GET "$branches/main"
        e8_api 201 owner POST "$git/members" --json "{\"user_id\":$uid,\"access_level\":30}"
        jq -e --argjson uid "$uid" '.id==$uid and .access_level==30' "$response"
        e8_api 201 outsider POST "$branches" --json "{\"branch\":\"$ref\",\"ref\":\"main\"}"
        jq -e --arg ref "$ref" --arg head "$head" '.name==$ref and .commit.id==$head' "$response"
        e8_api 200 outsider GET "$branches/$ref"
        jq -e --arg head "$head" '.commit.id==$head and .can_push==true' "$response"
        e8_api 200 owner PUT "$git/members/$uid" --json '{"access_level":20}'
        jq -e --argjson uid "$uid" '.id==$uid and .access_level==20' "$response"
        e8_api 200 outsider GET "$branches/$ref"
        jq -e --arg head "$head" '.commit.id==$head and .can_push==false' "$response"
        e8_api 403 outsider POST "$branches" --json "{\"branch\":\"$blocked\",\"ref\":\"main\"}"
        e8_api 404 owner GET "$branches/$blocked"
        e8_api 204 owner DELETE "$git/members/$uid"
        e8_api 404 outsider GET "$branches/$ref"
        e8_api 404 outsider POST "$branches" --json "{\"branch\":\"$blocked\",\"ref\":\"main\"}"
        e8_api 404 owner GET "$branches/$blocked"
        e8_api 204 owner DELETE "$branches/$ref"
        e8_api 404 owner GET "$branches/$ref" ;;
    protected_ref)
        e8_api 201 owner POST "$git/protected_branches" --json "{\"name\":\"$protected\",\"push_access_level\":40,\"merge_access_level\":40}"
        e8_api 200 developer GET "$git/repository/branches/$protected"
        jq -e '.protected and .can_push==false' "$response" ;;
    uploads)
        echo 'attachment bytes' > "$E7_ROOT/attachment.txt"
        e8_api 201 owner POST "$git/uploads" -F "file=@$E7_ROOT/attachment.txt"
        url=$(jq -er '.url | select(test("^/uploads/[a-f0-9]+/attachment.txt$"))' "$response")
        e8_api 200 owner GET "$git$url"
        cmp "$response" "$E7_ROOT/attachment.txt" ;;
    environment)
        e8_api 201 developer POST "$git/environments" --json "{\"name\":\"staging$suffix\"}"
        id=$(jq -er '.id' "$response")
        e8_api 200 reporter GET "$git/environments/$id"
        jq -e --arg name "staging$suffix" '.name==$name and .state=="available"' "$response" ;;
    group)
        for kind in group_labels group_milestones; do
            : > "$E7_ROOT/$kind.statuses"
            : > "$E7_ROOT/$kind.json"
        done
        : > "$E7_ROOT/move.statuses"
        : > "$E7_ROOT/move.json"
        : > "$E7_ROOT/share.statuses"
        : > "$E7_ROOT/share.json"
        : > "$E7_ROOT/group-variables.json"
        : > "$E7_ROOT/group-variables.statuses"
        name=$E7_LABEL-team$suffix
        e8_api 201 owner POST groups --json "{\"name\":\"$name\",\"path\":\"$name\",\"visibility\":\"private\"}"
        id=$(jq -er --arg name "$name" 'select(.full_path==$name and .visibility=="private") | .id | tonumber' "$response")
        e8_api 200 owner GET "groups/$id"
        jq -e --arg name "$name" '.full_path==$name and .visibility=="private"' "$response"
        e8_api 404 outsider GET "groups/$id"
        for kind in group_labels group_milestones; do
            if ! bash tools/e8/planning.sh "$kind" "$id"; then
                echo "Failed $kind on $E7_SIDE" >&2
                : > "$E7_ROOT/$kind.json"
            fi
        done
        (source tools/e8/inheritance.sh)
        # The group becomes read-only when deletion is scheduled. Record the
        # variable cycle now and report its result separately from group access.
        if ! bash tools/e8/ci-settings.sh ci_group_variables "$id"; then
            echo "Failed CI group variable check on $E7_SIDE" >&2
            : > "$E7_ROOT/group-variables.json"
        fi
        e8_api 202 owner DELETE "groups/$id" ;;
    project_transfer)
        cat "$E7_ROOT/move.statuses" >> "$witness"
        [[ -s $E7_ROOT/move.json ]]
        jq -e 'select(.history==["personal","group","deleted"])' "$E7_ROOT/move.json" > "$E7_ROOT/detail.json" ;;
    project_share)
        cat "$E7_ROOT/share.statuses" >> "$witness"
        [[ -s $E7_ROOT/share.json ]]
        jq -e 'select(.revoked==true)' "$E7_ROOT/share.json" > "$E7_ROOT/detail.json" ;;
    integration)
        url=http://127.0.0.1:39623/help
        e8_api 200 owner PUT "$ui/integrations/external-wiki" --json "{\"external_wiki_url\":\"$url\"}"
        e8_api 200 owner GET "$ui/integrations/external-wiki"
        jq -e --arg url "$url" '.active and .properties.external_wiki_url==$url' "$response" ;;
    notifications)
        issue=$ui/issues/$(jq -er '.iid' "$E7_ROOT/ui.json")
        if [[ -n $suffix ]]; then witness= e8_api 201 owner POST "$issue/subscribe"; fi
        e8_api 201 owner POST "$issue/unsubscribe"
        e8_api 304 owner POST "$issue/unsubscribe"
        e8_api 404 outsider POST "$issue/subscribe"
        e8_api 200 owner GET "$issue"
        jq -e '.subscribed==false' "$response"
        e8_api 201 owner POST "$issue/subscribe"
        e8_api 304 owner POST "$issue/subscribe"
        e8_api 200 owner GET "$issue"
        jq -e '.subscribed==true' "$response"
        e8_api 201 owner POST "$issue/unsubscribe"
        e8_api 200 owner GET "$issue"
        jq -e '.subscribed==false' "$response" ;;
    lfs_settings)
        registry=$(<"$E7_ROOT/registry/project")
        e8_api 200 owner GET "$registry"
        jq '{lfs_enabled}' "$response" > "$E7_ROOT/detail.json"
        jq -e '.lfs_enabled==true' "$response" ;;
    lfs)
        registry=$(<"$E7_ROOT/registry/project")
        e8_api 200 owner GET "$registry"
        jq -e --arg name "$E7_LABEL-registry" '.path==$name and .visibility=="private"' "$response"
        timeout 90 bash tools/e8/lfs.sh > "$E7_ROOT/lfs.log" 2>&1
        e8_api 200 reporter GET "$registry/repository/branches/main"
        jq -e --arg sha "$(git -C "$E7_ROOT/writer" rev-parse HEAD)" \
            --arg digest "$(sha256sum < "$E7_ROOT/reader/payload.bin" | cut -d' ' -f1)" \
            'select(.commit.id==$sha) | {commit:$sha,content_sha256:$digest}' \
            "$response" > "$E7_ROOT/detail.json" ;;
    standalone_push)
        ci=$(<"$E7_ROOT/ci/project")
        pipeline=$(<"$E7_ROOT/ci/verified-push")
        sha=$(<"$E7_ROOT/ci/head")
        [[ $ci =~ ^[0-9]+$ && $pipeline =~ ^[1-9][0-9]*$ && $sha =~ ^[0-9a-f]{40}$ ]]
        branch=e8-proof-a iid=2
        if [[ -n $suffix ]]; then branch=e8-proof-b iid=24; fi
        cat "$E7_ROOT/ci/push-statuses" >> "$witness"
        e8_api 200 owner GET "$ci/pipelines/$pipeline"
        jq -e --arg ref "$branch" --arg sha "$sha" --argjson iid "$iid" --argjson id "$pipeline" \
            'select(.status=="success" and .source=="push" and .sha==$sha and
                    .id==$id and .iid==$iid and .ref==$ref) |
             {branch:.ref,sha,source,deliveries:1,iid}' "$response" > "$E7_ROOT/detail.json"
        e8_api 404 outsider GET "$ci/pipelines/$pipeline"
        e8_api 200 owner GET "$ci/pipelines?ref=$branch&per_page=100"
        jq -e --arg ref "$branch" --argjson id "$pipeline" \
            'map(select(.ref==$ref)) | length==1 and .[0].id==$id' "$response" ;;
    ci_project_variables|ci_project_triggers) bash tools/e8/ci-settings.sh "$1" ;;
    ci_group_variables)
        cat "$E7_ROOT/group-variables.statuses" >> "$witness"
        [[ -s $E7_ROOT/group-variables.json ]]
        jq -e 'select(.kind=="ci_group_variables")' "$E7_ROOT/group-variables.json" > "$E7_ROOT/detail.json" ;;
    standalone_profile|standalone_access|standalone_readme) NODE_EXTRA_CA_CERTS="$E7_CA" node tools/e8/standalone.cjs "$1" ;;
    delivery) bash tools/e8/delivery.sh ;;
    *) exit 2 ;;
esac
