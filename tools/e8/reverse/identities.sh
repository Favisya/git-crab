#!/usr/bin/env bash
# Convert Forge principals to a fresh CE instance, with new passwords and PATs.
source "$(dirname "$0")/env.sh"
source "$(dirname "$0")/slot.sh"
cd "$FBASE"
if [[ $# == 1 && $1 == --seed-pair ]]; then
    [[ ${E8_LAB_SLOT:-} == "$E7_LABEL" && ! -e version && -s admin.hdr ]]
    [[ $CE_REVERSE_URL == http://127.0.0.1:3457 && $(docker port "$CE_REVERSE_CONTAINER" 8080/tcp) == 127.0.0.1:3457 ]]
    docker exec "$CE_REVERSE_CONTAINER" test -s "/var/opt/gitlab/$e8_original/db.oid"
    [[ $(target_sql -c 'SELECT count(*) FROM projects') == 0 ]]
    if [[ ! -s users.json ]]; then
        [[ $(target_sql -c 'SELECT count(*) FROM users WHERE user_type IS NULL AND admin=false') == 0 ]]
        jq -n --arg key "e8$(openssl rand -hex 6)" '["owner","developer","reporter","outsider"] |
            map(($key+.) as $u|{name:$u,username:$u,email:($u+"@example.invalid")})' >users.json
    fi
    accounts=$(cat users.json)
else
    [[ $# == 0 ]]
    accounts=$(source_sql -c 'SELECT json_agg(json_build_object(
        $$username$$,username,$$name$$,coalesce(display_name, username),$$email$$,primary_email,
        $$admin$$,instance_admin,$$blocked$$,blocked,$$bot$$,resource_bot,$$external$$,external)) FROM accounts')
fi
jq -e 'length==4 and all(.[]; (.username|test("^[A-Za-z0-9_]+$")) and
    .email==(.username+"@example.invalid") and (.blocked or .bot or .admin or .external|not))' <<<"$accounts" >/dev/null
if [[ $# == 0 && ! -e version ]]; then
    [[ $(target_sql -c 'SELECT count(*) FROM projects') == 0 ]]
    [[ $(target_sql -c 'SELECT count(*) FROM users WHERE user_type IS NULL AND admin=false') == 0 ]]
    printf '%s\n' "1-$E7_LABEL" >version
fi
if [[ $# == 0 ]]; then [[ $(<version) == "1-$E7_LABEL" ]]; fi
for role in owner developer reporter outsider; do
    account=$(jq -ce --arg role "$role" 'map(select(.username|endswith($role)))|select(length==1)|.[0]' <<<"$accounts")
    username=$(jq -er .username <<<"$account")
    if [[ ! -s $role.password ]]; then openssl rand -hex 21 > "$role.password"; fi
    if [[ ! -s $role.id ]]; then
        [[ $(api admin GET "users?username=$username" | jq length) == 0 ]]
        jq --rawfile p "$role.password" '{username,name,email,password:($p|rtrimstr("\n")),skip_confirmation:true}' <<<"$account" |
          api admin POST users --json @- | jq -er '.id' > "$role.id"
    fi
    uid=$(<"$role.id")
    if [[ ! -s $role.pat ]]; then
        jq -n --arg name "$E7_LABEL-recovery" --arg expires "$(date -u -d '+2days' +%F)" \
          '{name:$name,scopes:["api"],expires_at:$expires}' |
          api admin POST "users/$uid/personal_access_tokens" --json @- > "$role.pat"
    fi
    jq -er '"PRIVATE-TOKEN: "+.token' "$role.pat" > "$role.hdr"
    api "$role" GET user |jq -ce --arg r "$role" --arg name "$username" --argjson uid "$uid" \
        --slurpfile pat "$role.pat" --rawfile password "$role.password" \
        'select(.username==$name and .id==$uid and .state=="active") |
         {($r): {id,username,token:$pat[0].token,password:($password|rtrimstr("\n"))}}' > "$role.cred"
done
jq -se 'add|select(length==4)' owner.cred developer.cred reporter.cred outsider.cred > "$CE_REVERSE_CREDS"
if [[ $# == 1 ]]; then exit 0; fi
for kind in git registry ui ci; do
    project=$(source_sql -v path="$E7_LABEL-$kind" <<'SQL'
SELECT json_build_object('name',name,'display',coalesce(display_name,name),'uuid',id,'owner',owner,
    'description',description,'api_id',api_id,'visibility',visibility,'branch',default_branch)
FROM projects WHERE name=:'path' AND ready AND NOT archived AND deletion_marked_at IS NULL
SQL
    )
    path=$(jq -er --slurpfile users "$CE_REVERSE_CREDS" 'select(.visibility=="private" and
        .branch=="main" and .owner==$users[0].owner.username) | .owner+"/"+.name' <<<"$project")
    if [[ ! -s $kind.project ]]; then
        jq '{name:.display,path:.name,description,visibility,auto_devops_enabled:false,builds_access_level:"disabled"}' <<<"$project" |
            api owner POST projects --json @- > "$kind.project"
    fi
    id=$(jq -er '.id' "$kind.project")
    api owner GET "projects/$id" |jq -ce --arg path "$path" --argjson row "$project" \
      'select(.path_with_namespace==$path and .visibility=="private") |
       {($row.uuid):{id,path:$path,api_id:$row.api_id,namespace:.namespace.id,kind:$row.name}}' > "$kind.map"
done
jq -se --slurpfile users "$CE_REVERSE_CREDS" \
  '{version:1,projects:add,users:($users[0]|map({key:.username,value:.id})|from_entries)} |
   select((.projects|length)==4 and (.users|length)==4)' git.map registry.map ui.map ci.map > "$MAP"
