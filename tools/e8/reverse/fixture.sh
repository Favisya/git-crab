#!/usr/bin/env bash
# Switch only the stopped synthetic E8 Omnibus lab. No customer data.
source "$(dirname "$0")/env.sh"
source "$(dirname "$0")/slot.sh"
case "$1" in
    --rotate-synthetic)
        [[ ${E8_SLOT:-} =~ ^[ab]$ ]]
        parked=e8_324_${E7_LABEL}_$E8_SLOT
        if [[ -n ${E8_B_ATTEMPT:-} ]]; then
            [[ $E8_SLOT == b && $E8_B_ATTEMPT =~ ^[2-9]$ ]]
            parked=e8_324_${E7_LABEL}_r${E8_B_ATTEMPT}_b
        fi ;;
    --fresh-synthetic) parked=$e8_previous ;;
    --restore-synthetic) parked=$e8_destination ;;
    *) exit 2 ;;
esac
ce=$CE_REVERSE_CONTAINER
if [[ $1 != --restore-synthetic ]]; then [[ ! -e $FBASE/admin.hdr && ! -e $FBASE/version ]]; fi
[[ $CE_REVERSE_URL == http://127.0.0.1:3457 && $(docker port "$ce" 8080/tcp) == 127.0.0.1:3457 ]]
[[ $(docker inspect "$ce" -f '{{.Image}}') == sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831 ]]
# All changes require a fenced instance. Use tools/e8/fence.sh first.
docker exec -i "$ce" bash -s -- "$1" "$parked" "$e8_original" "$e8_previous" "$e8_converted" <<'LAB'
set -eu
umask 077
cd /var/opt/gitlab
pg() { gitlab-psql -XAt -v ON_ERROR_STOP=1 -d postgres "$@"; }
[[ $(gitlab-ctl status | awk -F'[: ]+' '/^run:/{print $2}') == postgresql ]]
[[ $(pg -c "select count(*) from pg_stat_activity where datname in ('gitlabhq_production','registry')") = 0 ]]
orig=$3
previous=$4
park=$2
case "$1" in
    --rotate-synthetic)
        [[ $park =~ ^e8_324_e7[0-9a-f]{8}_(a|b|r[2-9]_b)$ ]]
        folder=$park
        # Round A can choose its run label after provisioning its empty CE.
        if [[ $park == *_b ]]; then
            if [[ $orig == e8-324-original ]]; then
                compgen -G "e8_324_e7????????_a" >/dev/null
            else
                [[ -f $orig/db.oid && -f $orig/sha256 ]]
                (cd "$orig" && sha256sum --quiet -c sha256)
            fi
            if [[ $park == *_r?_b ]]; then
                prior=${park%_r?_b}_b
                [[ -f $prior/db.oid && -f $prior/sha256 ]]
                [[ $(pg -c "SELECT count(*) FROM pg_database WHERE datname IN
                    ('${prior}_gitlab','${prior}_registry') AND NOT datallowconn") == 2 ]]
            fi
        fi ;;
    --fresh-synthetic)
        folder=$orig
        if [[ $orig == e8-324-original ]]; then
            [[ $(pg -c "SELECT count(*) FROM pg_database WHERE datname LIKE 'e8_324_%'") == 0 ]]
        else
            [[ ! -e $5 && -d gitlab-ci/builds ]]
            [[ $(pg -c "SELECT count(*) FROM pg_database WHERE datname LIKE 'e8_%' AND datallowconn") == 0 ]]
        fi ;;
    --restore-synthetic) folder=$5 ;;
esac
if [[ $1 != --fresh-synthetic ]]; then
    [[ $(stat -c '%a:%u' "$orig") == 700:0 ]]
    [[ $(pg -c "SELECT count(*) FROM pg_database WHERE datname IN
        ('${previous}_gitlab','${previous}_registry') AND NOT datallowconn") == 2 ]]
    if [[ $1 == --restore-synthetic ]]; then (cd "$orig" && sha256sum --quiet -c sha256); fi
fi
[[ ! -e $folder ]]
[[ $(pg -c "SELECT count(*) FROM pg_database WHERE datname IN ('${park}_gitlab','${park}_registry')") == 0 ]]
stores=(git-data/repositories gitlab-rails/shared gitlab-rails/uploads .ssh redis/dump.rdb)
# Early versions of this lab stored only archived traces under shared. Park
# the untouched original live trace directory separately on the first rotation.
legacy=$orig-builds
if [[ $1 == --rotate-synthetic && $park == *_a && ! -d $orig/builds && ! -e $legacy && -d gitlab-ci/builds ]]; then
    [[ ! -L gitlab-ci/builds && -z $(find gitlab-ci/builds -type f -newer "$orig/db.oid" -print -quit) ]]
    mkdir -m 700 "$legacy"
    mv gitlab-ci/builds "$legacy/"
    (cd "$legacy" && find builds -type f -print0 |sort -z| xargs -0r sha256sum >sha256)
fi
if [[ $1 == --restore-synthetic && -d $legacy ]]; then
    [[ -d $legacy/builds && ! -d $orig/builds ]]
    if [[ -s $legacy/sha256 ]]; then (cd "$legacy" && sha256sum --quiet -c sha256); fi
fi
if [[ -d gitlab-ci/builds ]]; then stores+=(gitlab-ci/builds); fi
for thing in "${stores[@]}"; do [[ -e $thing && ! -L $thing ]]; done
mkdir -m 700 "$folder"
pg -c "select datname,oid from pg_database where datname in ('gitlabhq_production','registry') order by 1" > "$folder/db.oid"
[[ $(wc -l < "$folder/db.oid") == 2 ]]
pg -v main="${park}_gitlab" -v reg="${park}_registry" <<'SQL'
ALTER DATABASE gitlabhq_production ALLOW_CONNECTIONS false;
ALTER DATABASE registry ALLOW_CONNECTIONS false;
ALTER DATABASE gitlabhq_production RENAME TO :"main";
ALTER DATABASE registry RENAME TO :"reg";
SQL
for thing in "${stores[@]}"; do mv "$thing" "$folder/"; done
(cd "$folder" && find . -type f ! -path ./sha256 -print0 | sort -z | xargs -0 sha256sum >sha256)
if [[ $1 == --restore-synthetic ]]; then
    pg -c "ALTER DATABASE ${previous}_gitlab RENAME TO gitlabhq_production"
    pg -c "ALTER DATABASE ${previous}_registry RENAME TO registry"
    pg -c "select datname,oid from pg_database where datname in ('gitlabhq_production','registry') order by 1" |
        cmp - "$orig/db.oid"
    for thing in git-data/repositories gitlab-rails/{shared,uploads} .ssh redis/dump.rdb; do mv "$orig/${thing##*/}" "$thing"; done
    if [[ -d $legacy/builds ]]; then mv "$legacy/builds" gitlab-ci/builds
    elif [[ -d $orig/builds ]]; then mv "$orig/builds" gitlab-ci/builds; fi
    pg -c 'ALTER DATABASE gitlabhq_production ALLOW_CONNECTIONS true'
    pg -c 'ALTER DATABASE registry ALLOW_CONNECTIONS true'
    exit
fi
for thing in git-data/repositories gitlab-rails/{shared,uploads} .ssh; do
    mkdir "$thing"
    chown --reference="$folder/${thing##*/}" "$thing"
    chmod --reference="$folder/${thing##*/}" "$thing"
done
for sub in "$folder/shared"/*; do
    [[ -d $sub && ! -L $sub ]] || continue
    new=gitlab-rails/shared/${sub##*/}
    mkdir "$new"
    chown --reference="$sub" "$new"
    chmod --reference="$sub" "$new"
done
if [[ -d gitlab-ci ]]; then install -d -m 700 -o git -g git gitlab-ci/builds; fi
install -m 600 -o git -g git /dev/null .ssh/authorized_keys
pg -c 'CREATE DATABASE gitlabhq_production OWNER gitlab'
pg -c 'CREATE DATABASE registry OWNER registry'
gitlab-psql -XAt -v ON_ERROR_STOP=1 -d gitlabhq_production -c 'CREATE EXTENSION IF NOT EXISTS pg_trgm; CREATE EXTENSION IF NOT EXISTS btree_gist; CREATE EXTENSION IF NOT EXISTS plpgsql; CREATE EXTENSION IF NOT EXISTS pg_stat_statements;'
gitlab-ctl start redis
gitlab-ctl start gitaly
GITLAB_ROOT_PASSWORD=$(openssl rand -hex 21) SKIP_CLICKHOUSE_MIGRATIONS=true gitlab-rake gitlab:db:configure >"$folder-configure.log" 2>&1
[[ $(gitlab-psql -XAt -d gitlabhq_production -c 'select count(*) from projects') == 0 ]]
if [[ $1 == --rotate-synthetic && $park == *_a || $1 == --fresh-synthetic && $orig != e8-324-original ]]; then
    runuser -u registry -- /opt/gitlab/embedded/bin/registry database migrate up /var/opt/gitlab/registry/config.yml >"$folder-registry.log" 2>&1
    gitlab-ctl start registry
    gitlab-ctl start logrotate
fi
LAB
if [[ $1 == --restore-synthetic ]]; then exit 0; fi
cd "$FBASE"
docker exec "$CE_REVERSE_CONTAINER" bash -ec 'test -f "/var/opt/gitlab/$1/db.oid"; for svc in puma gitlab-kas gitlab-workhorse nginx sshd sidekiq; do gitlab-ctl start "$svc"; done' -- "$e8_original"
docker exec -i "$CE_REVERSE_CONTAINER" gitlab-rails runner - > admin.hdr 2>admin.log <<'RUBY'
abort if Project.exists?
s = ApplicationSetting.current
s.update!(gravatar_enabled:false, outbound_local_requests_whitelist:['127.0.0.1:39623'], signup_enabled:false,
          snowplow_enabled:false, gitlab_product_usage_data_enabled:false)
raise 'Unexpected frontend tracking' if Gitlab::Tracking::EventEligibilityChecker.send_frontend_events?
u = User.find_by_username!('root')
# CE expires tokens at midnight. Keep the same date horizon as the four test users.
token = u.personal_access_tokens.create!(name:'E8 reverse only disposable', scopes:[:api], expires_at: Date.current + 2.days)
puts "PRIVATE-TOKEN: #{token.token}"
RUBY
grep -q '^PRIVATE-TOKEN:' admin.hdr
for i in {1..100}; do if curl -qfs --noproxy '*' -H @admin.hdr "$CE_REVERSE_URL/api/v4/user" | jq -e '.username=="root"' >/dev/null; then echo ready; exit 0; fi; sleep 2; done; exit 1
