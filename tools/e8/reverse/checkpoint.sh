#!/usr/bin/env bash
# The offline source is a trusted synthetic E8 export. Never ingest third-party
# SQL, archives or credentials. Restores are private and read-only after loading.
source "$(dirname "$0")/env.sh"
base=$(cd "$(dirname "$0")" && pwd)
[[ $PGHOST == "$FBASE" && $PGPORT =~ ^[0-9]+$ && $PGUSER == bench && $PGDATABASE == postgres ]]
cd "$FBASE"
(
    cd "$CHECKPOINT"
    grep -E '  (\./)?forge.tar$' SHA256SUMS | sha256sum --quiet -c -
    cd direct
    grep -E '  (\./)?forge.sql$' SHA256SUMS | sha256sum --quiet -c -
)
sha256sum "$CHECKPOINT/direct/forge.sql" "$CHECKPOINT/forge.tar" >source.sha.new
if [[ ${1:-} == restore ]]; then
    [[ ! -e db && ! -e repos && ! -e source.sha ]]
    unset PGOPTIONS
    initdb -U bench -D db --locale=C.UTF-8 -A trust >initdb.log
    pg_ctl -D db -o "-h '' -p $PGPORT -k $PGHOST" -w -l pg.log start >&2
    source_sql -f "$CHECKPOINT/direct/forge.sql" >restore.log
    tar --no-same-owner -xf "$CHECKPOINT/forge.tar"
    export PGOPTIONS='-c default_transaction_read_only=on'
    mv source.sha.new source.sha
fi
if [[ ${1:-} != restore ]]; then cmp source.sha.new source.sha >&2; fi
[[ $(source_sql -c 'SHOW data_directory') == "$FBASE/db" ]]
schema=$(source_sql -c 'SELECT max(version) FROM _sqlx_migrations WHERE success')
[[ $(source_sql -c 'SELECT count(*) FROM _sqlx_migrations WHERE NOT success') == 0 ]]
case $schema in
    284) cp "$base/shape.v1" expected.counts ;;
    285|286)
        # 285 permits projects to inherit LFS from the immediate namespace.
        # A disabled or missing effective policy cannot be converted to enabled.
        [[ $(source_sql -c 'SELECT count(*) FROM projects p JOIN namespaces n ON n.id=p.namespace_id
             WHERE n.lfs_enabled IS TRUE AND p.lfs_enabled IS NOT FALSE AND forge_lfs_enabled(p.id) IS TRUE') == 4 ]]
        # 286 adds provenance to import receipts. Round A has no imported issues.
        sed "s/^_sqlx_migrations|258$/_sqlx_migrations|$((258 + schema - 284))/" "$base/shape.v1" >expected.counts ;;
    *) echo "Unsupported SQLx migration $schema" >&2; exit 1 ;;
esac
# A completed measurement replaces a queued job. A later write may also
# leave an old measurement alongside a pending refresh.
git_id=$(source_sql -c "SELECT id FROM projects WHERE name='$E7_LABEL-git'")
[[ $git_id =~ ^[0-9a-f-]{36}$ ]]
git_dir=$FBASE/repos/$git_id.git
head=$(git --git-dir="$git_dir" rev-parse --verify refs/heads/main)
[[ -z $(git --git-dir="$git_dir" for-each-ref "refs/heads/$E7_LABEL-granted") ]]
source_sql -v label="$E7_LABEL" -v head="$head" -f "$base/repository-state.sql" >>expected.counts
# Older captures predate the role-specific browser pass.
visits=1
if (( schema >= 286 )); then visits=3; fi
source_sql -v label="$E7_LABEL" -v visits="$visits" <<'SQL' | grep -Fx "navigation_project_visits|$visits" >>expected.counts
WITH history AS (
    SELECT v.username, p.name, v.visited_at FROM navigation_project_visits v JOIN projects p ON p.id=v.project_id
)
SELECT 'navigation_project_visits', count(*) FROM history
HAVING count(*)=:'visits' AND bool_and(isfinite(visited_at))
    AND count(*) FILTER (WHERE name=:'label'||'-ui' AND username LIKE '%owner')=1
    AND count(*) FILTER (WHERE name=:'label'||'-git' AND username LIKE '%reporter')=(:'visits'::int-1)/2
    AND count(*) FILTER (WHERE name=:'label'||'-git' AND username LIKE '%developer')=(:'visits'::int-1)/2;
SQL
LC_ALL=C sort -o expected.counts expected.counts
source_sql >source.counts <<'SQL'
SELECT format('select %L, count(*) from %I.%I having count(*)>0', relname,schemaname,relname)
FROM pg_stat_user_tables WHERE schemaname='public' ORDER BY relname COLLATE "C"
\gexec
SQL
cmp source.counts expected.counts >&2
source_sql -c "SELECT title FROM issues WHERE title LIKE '%-forge' OR title LIKE '%-ce'" >origin
[[ $(<origin) == "$E7_LABEL-forge" ]]
[[ $(source_sql -c 'SELECT count(*) FROM instance_settings WHERE signup_enabled AND can_create_group
    AND top_level_group_creation_enabled AND default_projects_limit=100000 AND minimum_password_length=8
    AND deletion_adjourned_period=30') == 1 ]]
# Resolve the required LFS object from the Git pointer rather than a request log.
uuid=$(source_sql -c "SELECT id FROM projects WHERE name='$E7_LABEL-registry'")
[[ $uuid =~ ^[0-9a-f-]{36}$ ]]
repo=$FBASE/repos/$uuid.git
oid=$(git --git-dir="$repo" show main:payload.bin | awk '/^oid sha256:/ {print substr($2,8)}')
[[ $oid =~ ^[a-f0-9]{64}$ ]]
[[ $(sha256sum <"$repo/forge-lfs/${oid:0:2}/${oid:2}" |cut -d' ' -f1) == "$oid" ]]
if [[ ${1:-} == restore || ${1:-} == source-only ]]; then exit 0; fi
[[ $(docker port "$CE_REVERSE_CONTAINER" 8080/tcp) == "${CE_REVERSE_URL#http://}" ]]
api admin GET version | jq -e '.version=="19.6.2" and .revision=="1d622aeef06"' >/dev/null
