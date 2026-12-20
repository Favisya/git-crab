# shellcheck shell=bash
# Reserve deleted IDs across conversion so bookmarks cannot point to new objects.
project_sequence_name() {
    case "$1/$2" in
        ce/project) echo projects_id_seq ;;
        forge/project) echo projects_api_id_seq ;;
        ce/saved-view) echo saved_views_id_seq ;;
        forge/saved-view) echo work_item_saved_views_id_seq ;;
        *) return 1 ;;
    esac
}

project_sequence() {
    local sql=$1 seq
    seq=$(project_sequence_name "$2" "${3:-project}") || return 1
    "$sql" -c "SELECT CASE WHEN is_called THEN last_value ELSE last_value - 1 END FROM $seq"
}

restore_project_sequence() {
    local source_sql=$1 source_side=$2 dest_sql=$3 dest_side=$4 file=$5 kind=${6:-project} high current seq
    seq=$(project_sequence_name "$dest_side" "$kind") || return 1
    high=$(project_sequence "$source_sql" "$source_side" "$kind") || return 1
    current=$(project_sequence "$dest_sql" "$dest_side" "$kind") || return 1
    [[ $high =~ ^[1-9][0-9]*$ || ( $kind == saved-view && $high == 0 ) ]] || return 1
    [[ $current =~ ^[0-9]+$ ]] || return 1
    if (( current < high )); then
        "$dest_sql" -c "SELECT setval('$seq', $high, true)" >/dev/null || return 1
    else
        high=$current
    fi
    [[ $(project_sequence "$dest_sql" "$dest_side" "$kind") == "$high" ]] || return 1
    printf '%s\n' "$high" > "$file"
}
