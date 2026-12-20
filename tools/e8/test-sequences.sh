#!/usr/bin/env bash
# Exercise the allocators in a private PostgreSQL cluster across a restart.
set -euo pipefail
umask 077
source tools/e8/snippet-sequence.sh
source tools/e8/project-sequence.sh
unset PGOPTIONS PGSERVICE PGSERVICEFILE PGHOSTADDR PGDATABASE PGUSER PGPORT
dir=$(mktemp -d "${TMPDIR:-/tmp}/e8-ids.XXXXXXXX")
export PGHOST=$dir PGPORT=18652 PGUSER=bench PGDATABASE=postgres
initdb --no-locale -E UTF8 -D "$dir/db" -U bench --auth-host=reject --auth-local=trust > "$dir/init.log"
start() { pg_ctl -D "$dir/db" -l "$dir/server.log" -o "-h '' -k $dir -p $PGPORT" -w start; }
stop() { if [[ -e $dir/db/postmaster.pid ]]; then pg_ctl -D "$dir/db" -m fast -w stop; fi; }
trap 'stop && rm -rf -- "$dir"' EXIT
start
sql() { psql -XqAt -v ON_ERROR_STOP=1 "$@"; }
[[ $(sql -c 'SHOW data_directory') == "$dir/db" ]]
sql <<'SQL'
CREATE ROLE observer LOGIN;
GRANT pg_read_all_data TO observer;
CREATE SCHEMA ce;
CREATE SCHEMA forge;
CREATE TABLE ce.snippets (id bigserial primary key,project_id integer);
CREATE TABLE forge.snippets (id bigserial primary key,project_id integer);
INSERT INTO ce.snippets(project_id) VALUES(12);
INSERT INTO forge.snippets(project_id) VALUES(17);
SELECT setval('ce.snippets_id_seq',4);
CREATE TABLE ce.projects (id bigserial primary key);
CREATE TABLE forge.projects (api_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY);
SELECT setval('ce.projects_id_seq',5);
ALTER SEQUENCE forge.projects_api_id_seq RESTART WITH 5;
CREATE TABLE ce.saved_views (id bigserial primary key);
CREATE TABLE forge.work_item_saved_views (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY);
INSERT INTO ce.saved_views DEFAULT VALUES;
DELETE FROM ce.saved_views;
SQL
snapshot_sql() { PGOPTIONS="-c default_transaction_read_only=on -c search_path=$origin" sql -U observer "$@"; }
writer_sql() { PGOPTIONS="-c search_path=$dest" sql "$@"; }
for origin in ce forge; do
    if [[ $origin == ce ]]; then
        dest=forge high=4 seq=projects_api_id_seq
    else
        dest=ce high=7 seq=projects_id_seq
        sql -c "SELECT setval('forge.snippets_id_seq',7);SELECT setval('forge.projects_api_id_seq',8)"
    fi
    for _ in 1 2; do
        restore_snippet_sequence snapshot_sql writer_sql "$dir/snippet"
        restore_project_sequence snapshot_sql "$origin" writer_sql "$dest" "$dir/project"
        restore_project_sequence snapshot_sql "$origin" writer_sql "$dest" "$dir/view" saved-view
    done
    stop
    start
    snippet_sequence snapshot_sql | cmp "$dir/snippet" -
    snippet_sequence writer_sql | cmp "$dir/snippet" -
    project_sequence snapshot_sql "$origin" | cmp "$dir/project" -
    project_sequence writer_sql "$dest" | cmp "$dir/project" -
    project_sequence snapshot_sql "$origin" saved-view | cmp "$dir/view" -
    project_sequence writer_sql "$dest" saved-view | cmp "$dir/view" -
    if [[ $dest == forge ]]; then
        [[ $(writer_sql -c "SELECT nextval('work_item_saved_views_id_seq')") == 2 ]]
    else
        [[ $(writer_sql -c "SELECT nextval('saved_views_id_seq')") == 3 ]]
    fi
    [[ $(writer_sql -c "SELECT nextval('snippets_id_seq')") == $((high+1)) ]]
    [[ $(writer_sql -c "SELECT nextval('$seq')") == $((high+2)) ]]
done
# Never wind back a destination already ahead of the source.
restore_project_sequence snapshot_sql "$origin" writer_sql "$dest" "$dir/project"
[[ $(<"$dir/project") == 9 ]]
