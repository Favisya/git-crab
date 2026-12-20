#!/usr/bin/env bash
# Test only a new Compose project with throwaway volumes and a random password.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
: "${GITCRAB_IMAGE:?Provide a local image to test}"
export GITCRAB_DB_PASSWORD GITCRAB_HTTP_PORT=13030
GITCRAB_DB_PASSWORD=$(openssl rand -hex 32)
unset COMPOSE_PROFILES GITCRAB_PUBLIC_URL
project="gitcrab-smoke-$(openssl rand -hex 10)"
compose=(docker compose --env-file /dev/null -p "$project" -f compose.hub.yaml)
start() {
    "${compose[@]}" up -d --no-build --wait --wait-timeout 180
    curl -fsS "$base/health/ready" | jq -e '.database == true and .storage == true'
    curl -fsS -c "$tmp/cookies" "$base/users/sign_in" > "$tmp/login"
    grep -q 'data-testid="login-page"' "$tmp/login"
    grep -q 'GitCrab</title>' "$tmp/login"
    grep -q '/assets/webpack/pages.sessions.new.' "$tmp/login"
    curl -fsS "$base/explore/projects" > "$tmp/explore"
    grep -q 'id="js-explore-projects"' "$tmp/explore"
    grep -q '/assets/webpack/pages.explore.projects.' "$tmp/explore"
}
base="http://127.0.0.1:$GITCRAB_HTTP_PORT"
tmp=$(mktemp -d)
trap '"${compose[@]}" down --volumes --timeout 10; rm -rf -- "$tmp"' EXIT
start
"${compose[@]}" exec -T app sh -ec '
    test "$(command -v gitcrab)" = /usr/local/bin/gitcrab
    test /usr/local/bin/gitcrab -ef /usr/local/bin/forge-server
    test -s /usr/share/doc/gitcrab/LICENSE
    test -s /usr/share/doc/gitcrab/docs/GitLab-LICENSE
    test -s /usr/share/doc/gitcrab/web/shell/icons-LICENSE.txt
    cd /usr/share/doc/gitcrab/ce
    for file in licenses/GITLAB-FOSS-LICENSE.txt licenses/OMNIBUS-LICENSE.txt provenance/yarn.lock provenance/package.json; do
        test -r "$file" && test -s "$file" || exit 1
    done
'
token=$("${compose[@]}" run --rm -T --no-deps app create-user imagecheck)
[[ -n $token ]]
password=$(openssl rand -hex 24)
printf '%s\n' "$password" | "${compose[@]}" run --rm -T --no-deps app set-password imagecheck
csrf=$(sed -n 's/.*<meta name="csrf-token" content="\([^"]*\)".*/\1/p' "$tmp/login")
[[ -n $csrf ]]
status=$(printf '%s' "$password" | curl -fsS -o /dev/null -w '%{http_code}' \
    -b "$tmp/cookies" -c "$tmp/cookies" -H "Origin: $base" \
    --data-urlencode "authenticity_token=$csrf" --data-urlencode 'user[login]=imagecheck' \
    --data-urlencode 'user[password]@-' "$base/users/sign_in")
[[ $status == 303 ]]
[[ $(curl -fsS -o /dev/null -w '%{http_code}' -b "$tmp/cookies" "$base/-/user_settings/profile") == 200 ]]
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraHeader GIT_CONFIG_VALUE_0
GIT_CONFIG_VALUE_0="Authorization: Basic $(printf 'imagecheck:%s' "$token" | base64 -w0)"
curl -fsS --user "imagecheck:$token" --json '{"name":"demo"}' "$base/api/projects" >/dev/null
repo="$base/imagecheck/demo.git"
git -C "$tmp" init --quiet -b main
printf 'persistent\n' > "$tmp/README.md"
git -C "$tmp" add README.md
git -C "$tmp" -c user.name=Test -c user.email=ci@example.test commit -qm 'Persistence check'
git -C "$tmp" push "$repo" HEAD:main
"${compose[@]}" down
start
[[ $(git ls-remote "$repo" refs/heads/main | cut -f1) == "$(git -C "$tmp" rev-parse HEAD)" ]]
