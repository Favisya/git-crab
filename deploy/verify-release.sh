#!/usr/bin/env bash
# Run from a checkout at the independently reviewed revision.
set -euo pipefail
dir=$(realpath "${1:?directory expected_sha version}")
sha=${2:?expected SHA}
version=${3:?version}
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
test "$(git rev-parse HEAD)" = "$sha"
cd "$dir"
verify=(gh attestation verify --repo git-rust/git-crab
    --signer-workflow git-rust/git-crab/.github/workflows/dockerhub.yml
    --source-ref refs/heads/main --source-digest "$sha")
if [[ -n ${TRUSTED_ROOT:-} ]]; then verify+=(--custom-trusted-root "$TRUSTED_ROOT"); fi
for file in SHA256SUMS *.tar.gz; do
    "${verify[@]}" "$file" --bundle files.jsonl
done
python3 "$OLDPWD/deploy/release.py" verify "$dir" "$sha" "$version"
sha256sum --strict --check SHA256SUMS
for repo in docker.io/ruthercode/gitcrab ghcr.io/git-rust/git-crab; do
    digest=$(jq -er --arg repo "$repo" '.images[$repo].index' release.json)
    "${verify[@]}" "oci://$repo@$digest" --bundle "${repo%%.*}.jsonl"
done
