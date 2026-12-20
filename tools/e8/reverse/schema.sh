# shellcheck shell=bash
# SQLx stores a SHA-384 digest of the SQL bytes. Check the entire applied
# prefix before using a version number to interpret an offline checkpoint.
check_schema() {
    local dir=$1 version=$2
    case $version in
        28[4-9]|29[0-9]|30[01]) ;;
        *) echo "Unsupported SQLx migration $version" >&2; return 1 ;;
    esac
    local expected actual
    expected=$(cd "$dir" && LC_ALL=C sha384sum [0-9][0-9][0-9][0-9]_*.sql |
        awk -v end="$version" '{v=substr($2,1,4)+0; if (v<=end) print v, $1}') || return 1
    actual=$(source_sql -F ' ' -c "SELECT version,encode(checksum,'hex') FROM _sqlx_migrations
        WHERE success ORDER BY version") || return 1
    [[ -n $expected && $actual == "$expected" ]] || {
        echo 'SQLx migration history does not match the supported GitCrab schema' >&2
        return 1
    }
}

# Migration 294 added group visits. Older checkpoints store only project visits.
visit_table() {
    if (( $1 >= 294 )); then echo navigation_namespace_visits; else echo navigation_project_visits; fi
}
