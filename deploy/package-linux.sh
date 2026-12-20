#!/usr/bin/env bash
# Package the native server from a locally tested image without rebuilding it.
set -euo pipefail
image=${1:?image version arch out_dir}
version=${2:?version}
arch=${3:?architecture}
out=$(realpath "${4:?output directory}")
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
[[ $arch == amd64 || $arch == arm64 ]]
test "$version" = "$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["package"]["version"])')"
sha=$(git rev-parse HEAD)
id=$(docker image inspect "$image" | jq -er --arg arch "$arch" --arg sha "$sha" --arg v "$version" '
    .[0] | select(.Os == "linux" and .Architecture == $arch and
        .Config.Labels["org.opencontainers.image.revision"] == $sha and
        .Config.Labels["org.opencontainers.image.version"] == $v) | .Id')
actual=$(docker run --rm "$id" --version)
test "${actual##* }" = "$version"
tmp=$(mktemp -d)
container=$(docker create "$id")
trap 'docker rm "$container" >/dev/null; rm -rf -- "$tmp"' EXIT
base="gitcrab-v$version-linux-$arch"
root="$tmp/$base"
mkdir -p "$root/bin" "$root/share/doc" "$out"
docker cp "$container:/usr/local/bin/gitcrab" "$root/bin/"
docker cp "$container:/usr/share/doc/gitcrab" "$root/share/doc/"
ln -s gitcrab "$root/bin/forge-server"
cp docs/linux.md "$root/README.md"
jq -n --arg version "$version" --arg commit "$sha" --arg platform "linux/$arch" --arg config "$id" \
    '{$version, $commit, $platform, $config}' > "$root/build.json"
tar --sort=name --mtime="@$(git show -s --format=%ct HEAD)" --owner=0 --group=0 \
    --numeric-owner --mode='u=rwX,go=rX' -C "$tmp" -cf - "$base" | gzip -n > "$out/$base.tar.gz"
python3 deploy/archive.py "$out/$base.tar.gz" "$version" "$arch" "$sha"
