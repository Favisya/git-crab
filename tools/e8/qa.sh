#!/usr/bin/env bash
# Run stock QA against this side's TLS listener, outside the load window.
set -euo pipefail
umask 077
: "${CE_CHECKOUT:?pinned GitLab FOSS source}"
pin=1d622aeef067af01274e9569ac3760c8c15c7e1d
bash tools/e8/require-ce.sh
hooks=$PWD/tools/ce/qa/qa_hooks.rb
mode=upstream_qa
setup=()
if [[ ${E8_QA_PRELOAD_USER:-0} == 1 ]]; then
    mode=upstream_qa_with_preload
    setup=(--require "$PWD/tools/ce/qa/qa_preload_user.rb")
fi
if [[ ${1:-} == --versions ]]; then
    # Check prerequisites before starting a workload or fencing a database.
    for client in git tar timeout certutil chromedriver; do command -v "$client" >/dev/null; done
    git -C "$CE_CHECKOUT" cat-file -e "$pin:qa/Gemfile.lock"
    ruby=${NATIVE_QA_RUBY:-ruby}
    bundler=${NATIVE_QA_BUNDLE:-$(command -v bundle)}
    version=$("$ruby" -e 'print RUBY_VERSION')
    bundle_version=$("$ruby" "$bundler" --version)
    driver=$(chromedriver --version)
    jq -ne --arg revision "$pin" --arg ruby "$version" --arg bundle "$bundle_version" \
        --arg mode "$mode" --arg driver "$driver" '{mode:$mode,revision:$revision,ruby:$ruby,bundler:$bundle,chromedriver:$driver,seed:20261}'
    exit
fi
: "${E7_ROOT:?}" "${E7_CREDS:?}" "${E7_BASE:?}" "${E7_CA:?}"
[[ $E7_BASE =~ ^https://127[.]0[.]0[.]1:[0-9]{1,5}$ && $E7_CA == /* && -s $E7_CA ]]
source tools/e8/exchange.sh
specs=(
    qa/specs/features/api/3_create/merge_request/view_merge_requests_spec.rb
    qa/specs/features/api/3_create/repository/files_spec.rb
    qa/specs/features/api/9_tenant_scale/users_spec.rb
    qa/specs/features/browser_ui/10_software_supply_chain_security/login/log_in_spec.rb
    qa/specs/features/browser_ui/3_create/repository/ssh_key_support_{create,delete}_spec.rb
    qa/specs/features/browser_ui/3_create/snippet/{create_personal_snippet_with_multiple_files,share_snippet}_spec.rb
)

# Test::Instance::All writes under qa/tmp. Give each parallel client fresh
# source, logs and a browser profile without modifying the shared checkout.
work=$(mktemp -d "${TMPDIR:-/tmp}/e8-qa.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
git -C "$CE_CHECKOUT" archive "$pin" qa gems/gitlab-utils config/bundler_setup.rb lib/gitlab_edition.rb \
    config/initializers/0_inject_enterprise_edition_module.rb |
    tar -xf - -C "$work"
unset SPEC_OPTS "${!QA_@}" "${!GITLAB_@}" "${!RSPEC_@}"
GITLAB_USERNAME=$(jq -er '.owner.username' "$E7_CREDS")
GITLAB_PASSWORD=$(jq -er '.owner.password' "$E7_CREDS")
GITLAB_QA_ACCESS_TOKEN=$(jq -er '.owner.token' "$E7_CREDS")
[[ -n $GITLAB_PASSWORD && $GITLAB_QA_ACCESS_TOKEN =~ ^[A-Za-z0-9_.-]+$ ]]
[[ $GITLAB_USERNAME =~ ^e8[0-9a-f]{12}owner$ ]]
owner() {
    local route=$1
    shift
    printf 'PRIVATE-TOKEN: %s\n' "$GITLAB_QA_ACCESS_TOKEN" |
        curl -qsS --noproxy '*' --cacert "$E7_CA" --max-time 30 -H @- "$E7_BASE/api/v4/$route" "$@"
}
keys() {
    owner 'user/keys?per_page=100' -f | jq -ecS 'select(type=="array" and length<100) | sort_by(.id)'
}
projects() {
    owner 'projects?owned=true&per_page=100' -f | jq -secS --arg user "$GITLAB_USERNAME" '
        select(length==1) | .[0] | select(type=="array" and length<100 and
            all(.[]; .visibility=="private" and (.path_with_namespace | startswith($user+"/")) and
                (.id|type=="number" and .>0 and .==floor)) and
            (unique_by(.id)|length)==length) |
        map({id,path_with_namespace,marked_for_deletion_on}) | sort_by(.id)'
}
snippets() {
    owner 'snippets?per_page=100' -f | jq -secS --arg user "$GITLAB_USERNAME" '
        select(length==1) | .[0] | select(type=="array" and length<100 and
            all(.[]; .author.username==$user and has("project_id") and
                (.id|type=="number" and .>0 and .==floor)) and
            (unique_by(.id)|length)==length) | sort_by(.id)'
}
owner user -f |
    jq -e --slurpfile c "$E7_CREDS" '.id==($c[0].owner.id|tonumber) and .username==$c[0].owner.username' >/dev/null
before=$(keys)
projects > "$work/projects.json"
jq -e 'all(.[]; .marked_for_deletion_on==null and (.path_with_namespace|contains("/api-basics-")|not))' \
    "$work/projects.json" >/dev/null
snippets > "$work/before.json"
jq -e 'all(.[]; .project_id!=null)' "$work/before.json" >/dev/null
export GITLAB_USERNAME GITLAB_PASSWORD GITLAB_QA_ACCESS_TOKEN
export QA_NO_ADMIN_ENV=true QA_CREATE_UNIQUE_TEST_USERS=false WEBDRIVER_HEADLESS=true
export HOME=$work/home SSL_CERT_FILE=$E7_CA SE_OFFLINE=true SE_AVOID_STATS=true
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
export BUNDLE_FROZEN=true BUNDLE_GEMFILE=$work/qa/Gemfile
mkdir -p "$HOME/.pki/nssdb"
certutil -N --empty-password -d "sql:$HOME/.pki/nssdb"
certutil -A -d "sql:$HOME/.pki/nssdb" -t 'C,,' -n e8 -i "$E7_CA"

export E8_QA_STARTS=$work/starts.jsonl
: > "$E8_QA_STARTS"
log=$E7_ROOT/qa.log
rc=0
(
    cd "$work/qa" || exit 1
    timeout 600 "${NATIVE_QA_RUBY:-ruby}" "${NATIVE_QA_BUNDLE:-$(command -v bundle)}" exec ruby bin/qa \
        Test::Instance::All "$E7_BASE" -- "${setup[@]}" --require "$hooks" --seed 20261 \
        --format json --out "$work/result.json" "${specs[@]}"
) >"$work/qa.log" 2>&1 || rc=$?
# Failure diagnostics can include the authenticated request URL.
redact() {
    jq -Rsjr --slurpfile c "$E7_CREDS" '
        split($c[0].owner.token) | join("[redacted]") |
        split($c[0].owner.password) | join("[redacted]")'
}
redact < "$work/qa.log" >"$log"
projects | jq -ec --arg user "$GITLAB_USERNAME" --slurpfile before "$work/projects.json" \
    --slurpfile starts "$E8_QA_STARTS" --slurpfile coverage tools/e8/coverage.json \
    -f tools/e8/qa-projects.jq > "$work/removed.json" || { echo "Unexpected QA project changes" >&2; exit 1; }
witness=
while read -r id path marked; do
    if [[ $marked == false ]]; then
        # The example failed before its own DELETE. Confirm the live path first.
        e8_api 200 owner GET "$id"
        jq -se --argjson id "$id" --arg path "$path" 'length==1 and (.[0] |
            .id==$id and .path_with_namespace==$path and .visibility=="private" and .marked_for_deletion_on==null)' \
            "$E7_ROOT/response" >/dev/null
        e8_api 202 owner DELETE "$id"
    fi
    e8_purge_marked_project "$id" "$path"
    e8_api 404 owner GET "$(jq -nr --arg path "$path" '$path|@uri')"
done < <(jq -r '.[] | [.id,.path,.marked] | @tsv' "$work/removed.json")
projects | cmp - "$work/projects.json" || { echo "QA changed the owner's project set" >&2; exit 1; }
# Both share examples use the same title. Validate the entire delta before
# deleting anything, even if the browser failed before it rendered the snippet.
created=$(snippets | jq -ec --slurpfile before "$work/before.json" '
    select(map(select(.project_id!=null))==$before[0]) |
    map(select(.project_id==null)) |
    select((map(select(.title=="Shared snippet"))|length)<=2 and
        (map(select(.title=="Personal snippet with multiple files"))|length)<=1 and
        all(.[]; (.title=="Shared snippet" and [.files[].path]==["code.py"]) or
            (.title=="Personal snippet with multiple files" and
             ([.files[].path]|sort)==["First file name","Second file name","Third file name"]))) |
    map({id,title,visibility})') || { echo "Unexpected QA snippet changes" >&2; exit 1; }
for id in $(jq -r '.[].id' <<<"$created"); do
    [[ $id =~ ^[1-9][0-9]*$ ]]
    [[ $(owner "snippets/$id" -X DELETE -o /dev/null -w '%{http_code}') == 204 ]]
    [[ $(owner "snippets/$id" -o /dev/null -w '%{http_code}') == 404 ]]
done
snippets | cmp - "$work/before.json" || { echo "QA changed the owner's snippet set" >&2; exit 1; }
[[ $(keys) == "$before" ]] || { echo "QA changed the owner's SSH key set" >&2; exit 1; }

# Dry runs report passed examples too. Require one real start per example,
# the exact pinned IDs and no failure outside the examples.
[[ -s $work/result.json ]] || exit 2
jq -se --arg mode "$mode" --argjson rc "$rc" --argjson created "$created" --rawfile log "$log" \
    --slurpfile starts "$E8_QA_STARTS" --slurpfile projects "$work/removed.json" \
    --slurpfile coverage tools/e8/coverage.json -f tools/e8/qa-result.jq "$work/result.json" || exit 2
if (( rc != 0 )) || jq -e '.summary.pending_count>0' "$work/result.json" >/dev/null; then
    # Keep RSpec messages private and separate from the start records.
    jq -r '.examples[] | select(.status!="passed") |
        [.id, (.exception.class // .status), (.exception.message // .pending_message // "" | split("\n")[0])] | @tsv' \
        "$work/result.json" | redact >>"$log"
    exit 2
fi
