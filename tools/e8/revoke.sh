# shellcheck shell=bash
# Called by tools/e7/git.sh on the same HTTPS and SSH listeners as the load.
source tools/e8/administration.sh
developer=$(jq -er '.developer.id | tonumber | select(.>0 and .==floor)' "$E7_CREDS")
response=$state/account.response
witness=/dev/null

refs_match() {
    timeout 60 git ls-remote --heads "$1" | sort -k2 | diff -u <(refs) -
}

ssh_rejected() {
    local file=$1 phase=$2 deadline=$((SECONDS+60)) status remaining
    shift 2
    [[ -s $file && -O $file && ! -L $file ]]
    as_user ssh probe "$file"
    while (( SECONDS < deadline )); do
        remaining=$((deadline-SECONDS))
        (( remaining > 0 )) || return 1
        if timeout "$remaining" git "$@" >"$state/ssh-denial.out" 2>"$state/ssh-denial.log"; then
            echo "$E7_SIDE accepted a revoked SSH key" >&2
            return 1
        else
            status=$?
        fi
        [[ $status == 128 && ! -s $state/ssh-denial.out ]] || return 1
        if grep -Fq 'Permission denied (publickey' "$state/ssh-denial.log"; then return 0; fi
        # CE enqueues AuthorizedKeysWorker after removing the database row.
        # A repository denial proves no read succeeded, but the old key can
        # still authenticate until that job finishes. Never retry a write.
        [[ $phase == removing && $1 == ls-remote ]] || return 1
        grep -Fxq "remote: The project you were looking for could not be found or you don't have permission to view it." \
            "$state/ssh-denial.log" || return 1
        echo "$E7_SIDE denied the repository read while SSH key removal was pending" >&2
        sleep 1
    done
    return 1
}

check_record() {
    local label=$1
    account_api developer GET "personal_access_tokens?revoked=true&search=$label" 200
    jq -e --arg label "$label" --argjson uid "$developer" '
      length==1 and (.[0] | .user_id==$uid and .name==$label and .revoked==true
      and .active==false and .scopes==["api"] and .expires_at!=null)' "$response" >/dev/null
}

check_previous() {
    local dir=$1 label=$2 pat_header=$1/revoked.hdr
    [[ -s $pat_header && -O $pat_header && ! -L $pat_header ]]
    (cd "$dir" && sha256sum revoked.hdr revoked | cmp - revoked.sha256)
    check_record "$label"
    account_api probe GET personal_access_tokens/self 401
    ssh_rejected "$dir/revoked" restored ls-remote "$ssh"
    account_api developer GET user/keys 200
    jq -e --arg title "$label" 'all(.[]; .title!=$title)' "$response" >/dev/null
    as_user https developer
    refs_match "$https"
}

if [[ $1 != revoke ]]; then
    [[ $E8_REPLAY == 1 ]]
    other=ce
    if [[ $E7_SIDE == ce ]]; then other=forge; fi
    if [[ $1 == revoked-read ]]; then known_host; fi
    # B's load keys do not exist yet or have already been cleaned up.
    # A's surviving Developer key must still read all branches over SSH.
    original=${E8_A%/results/input.json}/$other/git
    [[ -s $original/developer && -O $original/developer && ! -L $original/developer ]]
    as_user ssh developer "$original/developer"
    refs_match "$ssh"
    check_previous "$original" "$E7_LABEL-$other-revoked"
    if [[ $1 == revoked-durable ]]; then
        check_previous "$state" "$E7_LABEL-$E7_SIDE-revoked-b"
    fi
    return
fi

witness=$E7_ROOT/statuses
label=$E7_LABEL-$E7_SIDE-revoked
if [[ ${E8_REPLAY:-} == 1 ]]; then label+=-b; fi
pat_header=$state/revoked.hdr
[[ ! -e $pat_header && ! -e $state/revoked && $(refs | wc -l) == 32 ]]
ssh-keygen -q -t ed25519 -N '' -C "$label" -f "$state/revoked"
key=$(jq -nc --arg title "$label" --arg key "$(<"$state/revoked.pub")" '{$title,$key}')
payload=$(jq -nc --arg name "$label" --arg expires_at "$(date -u -d '+90 days' +%F)" \
    '{$name,$expires_at,scopes:["api"]}')
account_api developer GET user/keys 200
baseline=$(jq -ce 'map([.id,.title,.key]) | sort' "$response")
with_admin account_api admin POST "users/$developer/personal_access_tokens" 201 --json "$payload"
token_id=$(jq -er '.id | select(.>0 and .==floor)' "$response")
key_id=
trap 'if [[ -n $key_id ]]; then api developer DELETE "/user/keys/$key_id" >/dev/null; fi
      if [[ -n $token_id ]]; then api developer DELETE "/personal_access_tokens/$token_id" >/dev/null; fi' EXIT
jq -er '.token | select(type=="string" and length>0 and (test("[[:cntrl:]]")|not)) | "PRIVATE-TOKEN: "+.' \
    "$response" > "$pat_header"
account_api probe GET personal_access_tokens/self 200
jq -e --argjson id "$token_id" --argjson uid "$developer" --argjson request "$payload" \
    '.id==$id and .user_id==$uid and .active==true and .revoked==false and contains($request)' \
    "$response" >/dev/null
account_api probe POST user/keys 201 --json "$key"
key_id=$(jq -er '.id | select(.>0 and .==floor)' "$response")
account_api developer GET "user/keys/$key_id" 200
jq -e --argjson id "$key_id" --argjson key "$key" \
    '.id==$id and .title==$key.title and (.key|split(" ")[:2])==($key.key|split(" ")[:2])' "$response" >/dev/null
as_user ssh revoked
refs_match "$ssh"
branch=HEAD:refs/heads/$label
timeout 60 git -C "$repo" push --dry-run -q "$ssh" "$branch"
# The negative checks after cutover must retry the exact credentials that
# just succeeded. Neither the credentials nor their hashes enter the report.
(cd "$state" && sha256sum revoked.hdr revoked > revoked.sha256)
account_api probe DELETE personal_access_tokens/self 204
revoked_id=$token_id
token_id=
account_api probe GET personal_access_tokens/self 401
account_api developer DELETE "user/keys/$key_id" 204
deleted_id=$key_id
key_id=
trap - EXIT
account_api developer GET "user/keys/$deleted_id" 404
account_api probe POST user/keys 401 --json "$key"
account_api developer GET "personal_access_tokens/$revoked_id" 200
jq -e --argjson id "$revoked_id" --argjson request "$payload" \
    '.id==$id and .revoked==true and .active==false and contains($request)' "$response" >/dev/null
check_record "$label"
account_api developer GET user/keys 200
jq -e --argjson before "$baseline" '(map([.id,.title,.key])|sort)==$before' "$response" >/dev/null
ssh_rejected "$state/revoked" removing ls-remote "$ssh"
ssh_rejected "$state/revoked" removed -C "$repo" push -q "$ssh" "$branch"
as_user https developer
refs_match "$https"
jq -n --arg refs "$(refs | sha256sum | cut -d' ' -f1)" \
    '{sshReadDenied:true,sshWriteDenied:true,keysRestored:true,refsUnchanged:true,$refs}' > "$E7_ROOT/detail.json"
