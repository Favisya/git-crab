#!/usr/bin/env bash
# Scan the shipped files plus the declared dependencies in their lockfiles.
set -euo pipefail
image=${1:?image version arch out_dir}
version=${2:?version}
arch=${3:?architecture}
out=${4:?output directory}
case "$arch" in
    amd64) sha=8bf6b1b9f1cd0b9eaca595f8f4b45f5d2815850a5b0f78d31fac0023772d24e8 ;;
    arm64) sha=3d9c44f7ce58599d3bd81461dfec1db79d0df5590485376831b079896448b1e2 ;;
    *) exit 1 ;;
esac
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
curl -fsSL --retry 3 "https://github.com/anchore/syft/releases/download/v1.58.0/syft_1.58.0_linux_$arch.tar.gz" -o "$tmp/syft.tar.gz"
echo "$sha  $tmp/syft.tar.gz" | sha256sum --strict -c
tar -xzf "$tmp/syft.tar.gz" -C "$tmp" syft
base="gitcrab-v$version-linux-$arch"
python3 deploy/archive.py "$out/$base.tar.gz" "$version" "$arch" "$(git rev-parse HEAD)" "$tmp"
export SYFT_CHECK_FOR_APP_UPDATE=false
"$tmp/syft" scan "dir:$tmp/$base" --source-name "$base" --source-version "$version" \
    -o "spdx-json=$out/$base.archive.spdx.json"
"$tmp/syft" scan "docker:$image" --select-catalogers +rust-cargo-lock-cataloger,+javascript-lock-cataloger \
    -o "spdx-json=$out/$base.image.spdx.json"
for kind in archive image; do
    jq -e --arg v "$version" --arg kind "$kind" '
        .packages | map({key: .name, value: .versionInfo}) | from_entries |
        .["forge-server"] == $v and .axum and .vue and .["@gitlab/ui"] and
        ($kind == "archive" or (.git and .["postgresql-client-17"]))
    ' "$out/$base.$kind.spdx.json"
done
