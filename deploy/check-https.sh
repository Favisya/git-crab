#!/usr/bin/env bash
# Read-only external acceptance check. No SSH or registry credentials.
set -euo pipefail
domain=${1:-}
revision=${2:-}
[[ $# == 2 && $domain =~ ^[a-z0-9][a-z0-9.-]*\.[a-z]{2,}$ && $domain != *..* ]] || exit 64
[[ $revision =~ ^[0-9a-f]{40}$ ]] || exit 64
umask 077
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT

# Keep connection errors distinct from responses from the wrong application.
check() {
    local route=$1 body=$2 result code
    result=$(curl --silent --max-time 15 --connect-timeout 8 --proto '=https' \
        --output "$dir/$body" --write-out '%{http_code}:%header{x-gitcrab-revision}' \
        "https://$domain$route") || {
        code=$?
        echo "::error::HTTPS $route failed with curl exit $code."
        return "$code"
    }
    if [[ ${result%%:*} != 200 ]]; then
        echo "::error::HTTPS $route returned HTTP ${result%%:*}."
        return 1
    fi
    if [[ $body == ready && ${result#*:} != "$revision" ]]; then
        echo '::error::Readiness returned a different revision or no revision header.'
        return 1
    fi
}
check /health/ready ready
jq -e '.database == true and .storage == true' "$dir/ready" >/dev/null || {
    echo '::error::Storage or database readiness failed.'
    exit 1
}
check /users/sign_in login
grep -q 'data-testid="login-page"' "$dir/login" && grep -q 'GitCrab</title>' "$dir/login" || {
    echo '::error::Missing GitCrab login form or title.'
    exit 1
}
echo "::notice::Public HTTPS, revision, database, storage and sign-in passed for $revision."
