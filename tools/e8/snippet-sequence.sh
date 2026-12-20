# shellcheck shell=bash
# The single project snippet survives. API and stock QA checks create and
# delete personal snippets, consuming later IDs in the same global sequence.
snippet_sequence() {
    "$1" -c "SELECT json_build_object('id',s.id,'last',q.last_value)
        FROM snippets s CROSS JOIN snippets_id_seq q
        WHERE s.project_id IS NOT NULL AND s.id>0 AND q.is_called AND q.last_value>=s.id
        AND (SELECT count(*) FROM snippets)=1" |
        jq -sce 'select(length==1) | .[0]'
}

restore_snippet_sequence() {
    local frozen current last
    frozen=$(snippet_sequence "$1")
    current=$(snippet_sequence "$2")
    last=$(jq -er --argjson current "$current" '
        select(.id==$current.id and .last>=$current.last) | .last' <<<"$frozen")
    [[ $last =~ ^[1-9][0-9]*$ ]]
    "$2" -v last="$last" <<'SQL' >/dev/null
SELECT setval('snippets_id_seq', :'last'::bigint)
FROM snippets_id_seq WHERE last_value < :'last'::bigint;
SQL
    [[ $(snippet_sequence "$2") == "$frozen" ]]
    printf '%s\n' "$frozen" > "$3"
}
