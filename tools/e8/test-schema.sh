#!/usr/bin/env bash
# Check the migration boundary and reject a same-number, different-SQL snapshot.
set -euo pipefail
source tools/e8/reverse/schema.sh
: "${FORGE_BIN:?path to the current GitCrab server}"
umask 077
root=$(mktemp -d /tmp/e8-schema.XXXXXXXX)
cleanup() {
    if [[ -f $root/db/postmaster.pid ]]; then
        pg_ctl -D "$root/db" -m fast -w stop >/dev/null || return 1
    fi
    rm -rf -- "$root"
}
trap cleanup EXIT
unset PGOPTIONS PGSERVICE PGSERVICEFILE PGHOSTADDR
export PGHOST=$root PGPORT=18522 PGUSER=bench PGDATABASE=postgres
initdb -D "$root/db" -U bench --auth-host=reject --auth-local=trust --locale=C.UTF-8 >/dev/null
pg_ctl -D "$root/db" -o "-h '' -k $root -p $PGPORT" -w -l "$root/log" start >/dev/null
source_sql() { psql -XqAt -v ON_ERROR_STOP=1 "$@"; }
[[ $(source_sql -c 'SHOW data_directory') == "$root/db" ]]
DATABASE_URL="postgres://bench@localhost:$PGPORT/postgres?host=$root" "$FORGE_BIN" create-user tester >/dev/null
check_schema migrations 301
[[ $(visit_table 301) == navigation_namespace_visits ]]
[[ $(source_sql -c "SELECT to_regclass('$(visit_table 301)') IS NOT NULL") == t ]]
source_sql -c 'DELETE FROM _sqlx_migrations WHERE version > 299'
check_schema migrations 299
source_sql -c 'DELETE FROM _sqlx_migrations WHERE version > 293'
check_schema migrations 293
[[ $(visit_table 293) == navigation_project_visits ]]
source_sql -c "UPDATE _sqlx_migrations SET checksum='wrong' WHERE version=287"
if check_schema migrations 293 2>"$root/error"; then exit 1; fi
grep -q 'history does not match' "$root/error"
source_sql -c 'DELETE FROM _sqlx_migrations WHERE version > 286'
check_schema migrations 286
