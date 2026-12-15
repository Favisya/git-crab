# Read and idempotently update one setting on the disposable pair. The public
# runner never accepts a caller-supplied administrator token or database URL.
[[ $E7_LABEL =~ ^e7[0-9a-f]{8}$ && $E8_LAB_SLOT =~ ^e7[0-9a-f]{8}$ ]]
[[ -O $E7_RUN && ! -L $E7_RUN && -O $E7_CA ]]
owner=$(jq -er .owner.username "$E7_CREDS")
[[ $owner =~ ^e8[0-9a-f]{12}owner$ ]]

settings() {
    local role=$1 method=$2 expected=$3 status
    local args=()
    if [[ $method == PUT ]]; then args=(--json "{\"default_projects_limit\":$4}"); fi
    status=$(
        if [[ $role == admin && $E7_SIDE == ce ]]; then
            cat "$admin"
        else
            if [[ $role == admin ]]; then role=owner; fi
            jq -er --arg role "$role" '"PRIVATE-TOKEN: "+.[$role].token' "$E7_CREDS"
        fi | curl -qsS --noproxy '*' --cacert "$E7_CA" --max-time 30 --header @- -o "$response" \
            -w '%{http_code}' -X "$method" "$E7_BASE/api/v4/application/settings" "${args[@]}"
    )
    echo "$status" >> "$witness"
    [[ $status == "$expected" ]]
    if [[ $status == 200 ]]; then jq -e '.default_projects_limit==100000' "$response"; fi
}

if [[ $E7_SIDE == ce ]]; then
    [[ $E7_BASE == https://127.0.0.1:18446 ]]
    if [[ ${E8_REPLAY:-} == 1 ]]; then admin=$FBASE/admin.hdr
    else admin=${E7_CE_CREDS%/*}/admin.hdr; fi
    [[ -s $admin && -O $admin && ! -L $admin ]]
else
    [[ $E7_SIDE == forge && $E7_BASE == https://127.0.0.1:18447 ]]
    if [[ ${E8_REPLAY:-} == 1 ]]; then
        dir=$E8_OUTPUT
        export PGHOST=$dir/dbsocket
        export DATABASE_URL="postgres://bench@localhost:18452/postgres?host=$PGHOST"
    else
        dir=$E7_RUN/forge
        export PGHOST=127.0.0.1
        PGPASSWORD=$(<"$dir/password")
        export PGPASSWORD DATABASE_URL="postgres://bench:$PGPASSWORD@127.0.0.1:18452/postgres?sslmode=disable"
    fi
    db=(psql -XAtq -v ON_ERROR_STOP=1 -U bench -p 18452 -d postgres)
    [[ $dir =~ ^/[a-zA-Z0-9._/-]+$ && -O $dir/db && ! -L $dir/db ]]
    [[ $("${db[@]}" -c 'SHOW data_directory') == "$dir/db" ]]
    [[ $("${db[@]}" -c "SELECT count(*)=4 AND NOT bool_or(instance_admin)
       AND (SELECT count(*) FROM projects WHERE owner='$owner' AND name LIKE '$E7_LABEL-%')=4 FROM accounts") == t ]]
fi

settings owner GET 403
if [[ $E7_SIDE == forge ]]; then
    # This account is generated solely for the current isolated run. Revoke
    # before the next case, even if a request or assertion fails.
    trap '"$FORGE_BIN" revoke-instance-admin "$owner" || exit 1' EXIT
    "$FORGE_BIN" grant-instance-admin "$owner"
fi
settings admin GET 200
settings outsider GET 403
settings outsider PUT 403 99999
settings admin GET 200
settings admin PUT 200 100000
settings admin GET 200
if [[ $E7_SIDE == forge ]]; then
    "$FORGE_BIN" revoke-instance-admin "$owner"
    trap - EXIT
fi
settings owner GET 403
