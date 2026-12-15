# shellcheck shell=bash
# The caller supplies a private $work directory and api ROLE PATH STATUS, writing $work/response.
verify_review_versions() {
    local reviews=$1 project=$2 mr=$3 iid=$4 side=$5
    local versions="projects/$project/merge_requests/$iid/versions" page path version count precision
    local expected=$work/review-expected.ndjson pages=$work/review-pages.ndjson details=$work/review-details.ndjson
    case "$side" in
        ce) precision=3 ;; # Rails serializes timestamps to milliseconds.
        forge) precision=6 ;;
        *) return 1 ;;
    esac
    jq -sce --argjson iid "$iid" '
        map(select(.iid==$iid)) | select(length==1) | .[0] |
        # Prepared single-version checkpoints produced before #334 have no inventory.
        if has("inline_diff_ids") then . else .inline_diff_ids=[.latest_merge_request_diff_id] end |
        select((.inline_diff_ids|length)>0 and .inline_diff_ids==(.inline_diff_ids|unique)
            and .inline_diff_ids==[.inline_diffs[].id] and .inline_diff_ids[-1]==.latest_merge_request_diff_id) |
        .inline_diffs | reverse[]' "$reviews" > "$expected" || return 1
    count=$(wc -l < "$expected")
    : > "$pages"
    for ((page=1; page<=count/100+1; page++)); do
        path="$versions?per_page=100&page=$page"
        api developer "$path" 200 || return 1
        jq -sce 'select(length==1 and (.[0]|type=="array")) | .[0]' "$work/response" >> "$pages" || return 1
        api outsider "$path" 404 || return 1
    done
    jq -ser --slurpfile expected "$expected" --argjson mr "$mr" --argjson digits "$precision" '
        def instant:
            (capture("^(?<time>[0-9T:-]{19})(?:[.](?<fraction>[0-9]{1,6}))?(?:Z|[+]00:00)$")
                // error("expected UTC timestamp")) |
            .time + "." + ((.fraction + "000000")[:$digits]);
        def summary: [.id,.state,.real_size,.base_commit_sha,.start_commit_sha,.head_commit_sha,
            .patch_id_sha,(.created_at|instant)];
        add | select(all(.[]; .merge_request_id==$mr) and map(summary)==($expected|map(summary))) |
        .[].id' "$pages" > "$work/review-ids" || return 1

    : > "$details"
    while IFS= read -r version; do
        api developer "$versions/$version" 200 || return 1
        jq -sce 'select(length==1 and (.[0]|type=="object")) | .[0]' "$work/response" >> "$details" || return 1
        api outsider "$versions/$version" 404 || return 1
    done < "$work/review-ids"
    jq -es --slurpfile expected "$expected" --slurpfile pages "$pages" '
        ($pages|add) as $list | . as $details |
        length==($expected|length) and all(range(length); . as $i |
            $details[$i] | del(.diffs,.commits)==$list[$i] and .diffs==$expected[$i].files
                and [.commits[].id]==$expected[$i].commits)' "$details" >/dev/null
}
