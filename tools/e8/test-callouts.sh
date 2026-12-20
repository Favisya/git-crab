#!/usr/bin/env bash
# Exercise both schemas in a disposable socket-only PostgreSQL cluster.
set -euo pipefail
umask 077
source tools/e8/callouts.sh
root=$(mktemp -d "${TMPDIR:-/tmp}/e8-callouts.XXXXXXXX")
export PGHOST=$root PGPORT=18521 PGUSER=bench PGDATABASE=postgres
cleanup() {
    if [[ -f $root/db/postmaster.pid ]]; then
        pg_ctl -D "$root/db" -m fast -w stop >/dev/null || return 1
    fi
    rm -rf -- "$root"
}
trap cleanup EXIT
initdb -D "$root/db" -U bench -A trust --locale=C.UTF-8 >/dev/null
pg_ctl -D "$root/db" -o "-h '' -k $root -p $PGPORT" -w -l "$root/log" start >/dev/null
db() { psql -XqAt -v ON_ERROR_STOP=1 "$@"; }
db <<'SQL'
CREATE TABLE users (id bigint PRIMARY KEY, username text UNIQUE);
CREATE TABLE accounts (username text PRIMARY KEY);
CREATE TABLE user_callouts (user_id bigint NOT NULL REFERENCES users, feature_name integer NOT NULL,
    dismissed_at timestamptz, UNIQUE(user_id,feature_name));
INSERT INTO users VALUES (9,'owner'),(42,'guest');
INSERT INTO accounts SELECT username FROM users;
\i migrations/0204_repository_user_callouts.sql
SQL
callout_rows ce db > "$root/empty"
restore_callouts forge db "$root/empty"
db <<'SQL'
INSERT INTO user_callouts VALUES
    (9,129,'2026-12-15 22:00:00.123456+02'),
    (9,121,'2026-12-15 20:28:08.338767+00'),
    (42,121,'2026-12-13 07:00:00+00');
SQL
callout_rows ce db > "$root/saved"
for pass in 1 2; do restore_callouts forge db "$root/saved"; done
[[ $(db -c "SELECT count(*) FROM user_callout_dismissals WHERE feature_name='file_tree_browser_popover'") == 2 ]]
db -c "TRUNCATE user_callouts; UPDATE users SET id=id+100"
callout_rows forge db > "$root/reverse"
for pass in 1 2; do restore_callouts ce db "$root/reverse"; done
[[ $(db -c "SELECT user_id FROM user_callouts WHERE feature_name=129") == 109 ]]
db -c "UPDATE user_callouts SET dismissed_at=dismissed_at+interval '1 microsecond' WHERE user_id=142"
if restore_callouts ce db "$root/saved" >/dev/null 2>&1; then exit 1; fi
db -c 'UPDATE user_callouts SET feature_name=999 WHERE user_id=142'
callout_rows ce db > "$root/unknown"
if restore_callouts forge db "$root/unknown" >/dev/null 2>&1; then exit 1; fi
callout_rows forge db | cmp "$root/saved" -
