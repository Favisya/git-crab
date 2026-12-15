# Source from run.sh with a private E7_RUN and a fresh set of fixture accounts.
init_db() {
    local dir=$E7_RUN/forge
    openssl rand -hex 24 > "$dir/password"
    initdb --no-locale -E UTF8 -D "$dir/db" -U bench --auth-host=scram-sha-256 \
        --auth-local=peer --pwfile="$dir/password" > "$dir/init.log"
    pg_ctl -D "$dir/db" -l "$dir/pg.log" -o "-h 127.0.0.1 -k $dir -p 18452" -w start
    head -1 "$dir/db/postmaster.pid" > "$dir/postgres.pid"
}

forge_env() {
    export DATABASE_URL="postgres://bench:$(<"$E7_RUN/forge/password")@127.0.0.1:${1:-18456}/postgres?sslmode=disable"
    export FORGE_REPOS=$E7_RUN/forge/repos FORGE_GRAVATAR_ENABLED=false
    export FORGE_SSH_LISTEN=127.0.0.1:18451 FORGE_LISTEN=127.0.0.1:18450
    export FORGE_PUBLIC_URL=$E7_FORGE_BASE FORGE_SSH_PUBLIC_PORT=18449
}

create_accounts() {
    local dir=$E7_RUN/forge role username
    for role in owner developer reporter outsider; do
        username=$(jq -er --arg r "$role" '.[$r].username' "$E7_CE_CREDS")
        "$FORGE_BIN" create-user "$username" > "$dir/$role.token"
        jq -er --arg r "$role" '.[$r].password' "$E7_CE_CREDS" | "$FORGE_BIN" set-password "$username"
        "$FORGE_BIN" set-primary-email "$username" "$username@example.invalid"
    done
}

launch_forge() {
    local dir=$E7_RUN/forge
    "$FORGE_BIN" serve >> "$dir/server.log" 2>&1 &
    echo $! > "$dir/forge.pid"
    for _ in {1..120}; do
        kill -0 "$(<"$dir/forge.pid")" || return 1
        if curl -qfs --noproxy '*' --max-time 1 --cacert "$E7_CA" "$FORGE_PUBLIC_URL/users/sign_in" -o /dev/null; then return; fi
        sleep 0.25
    done
    echo 'Forge startup failed' >&2
    return 1
}

read_accounts() {
    local dir=$E7_RUN/forge role
    for role in owner developer reporter outsider; do
        printf 'PRIVATE-TOKEN: %s\n' "$(<"$dir/$role.token")" |
            curl -qfsS --noproxy '*' --cacert "$E7_CA" --header @- "$FORGE_PUBLIC_URL/api/v4/user" |
            jq -ce --arg r "$role" --slurpfile ce "$E7_CE_CREDS" --rawfile token "$dir/$role.token" \
                'select(.username==$ce[0][$r].username) | {($r): {id,username,token:($token|rtrimstr("\n")),password:$ce[0][$r].password}}'
    done > "$dir/accounts"
    jq -se 'add | select(length == 4)' "$dir/accounts" > "$dir/creds.json"
}
