#!/usr/bin/env bash
# Package pinned GitLab FOSS CE assets from a running local container.
set -euo pipefail
umask 077
export LC_ALL=C

fail() {
    printf '%s\n' "$1" >&2
    exit 1
}

repository=false
project=false
while [[ ${1:-} == --repository || ${1:-} == --project ]]; do
    if [[ $1 == --repository ]]; then
        repository=true
    else
        project=true
    fi
    shift
done
[[ $# == 2 || $# == 3 ]] || fail "Usage: $0 [--repository] [--project] RUNNING_CE_CONTAINER NEW_PACKAGE.tar.gz [profile|account]"
variant=${3:-}
if [[ $# == 3 ]]; then
    case $variant in
        profile) [[ $repository == false && $project == false ]] || fail 'Use account for combined repository, project and profile assets' ;;
        account) [[ $repository == true && $project == true ]] || fail 'Combine account with both --repository and --project' ;;
        *) fail 'The optional asset package name is profile or account' ;;
    esac
fi
container=$1
output=$2
[[ $container =~ ^[[:alnum:]][[:alnum:]_.-]*$ ]] || fail 'Invalid container name'
[[ $output == *.tar.gz ]] || fail 'Output filename must end in .tar.gz'
[[ ! -e $output && ! -L $output ]] || fail "Output already exists: $output"

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
manifest=$script_dir/ce-19.6.2-blob-assets.json
manifest_hash=ab3ebc26fed014032cfb3ffd545833bf6fd71b2a79888ae568958e62d62dc219
profile_manifest=$script_dir/ce-19.6.2-profile-assets.json
profile_manifest_hash=fc6e352cf51cfdab92e7c66464e464c1ab95bc405a4abc28eb1d3373bbdf23ed
source_commit=1d622aeef067af01274e9569ac3760c8c15c7e1d
image=sha256:f0e3d703314267518b87f9b46d8065c51e4023d7769f255c1471d16a15922831
image_digest=gitlab/gitlab-ce@sha256:926ff73d53698c1e3724e65a8be5cc980bd18104f87db6d8d461c6f7a84d7bba
package='gitlab-ce 19.6.2-ce.0 amd64'
rails=/opt/gitlab/embedded/service/gitlab-rails

file_hash() {
    local checksum
    checksum=$(sha256sum < "$1")
    printf '%s\n' "${checksum%% *}"
}

[[ $(file_hash "$manifest") == "$manifest_hash" ]] || fail 'Stock CE asset manifest digest mismatch'
if [[ -n $variant ]]; then
    [[ $(file_hash "$profile_manifest") == "$profile_manifest_hash" ]] || fail 'Stock CE profile manifest digest mismatch'
fi
[[ $(docker inspect --format '{{.Image}}' "$container") == "$image" ]] || fail 'Container is not running the pinned GitLab CE image'
image_digests=$(docker image inspect --format '{{json .RepoDigests}}' "$image")
jq -e --arg digest "$image_digest" '(. // []) | index($digest) != null' <<< "$image_digests" > /dev/null || fail 'Pinned image repository digest is missing'
[[ $(docker exec "$container" dpkg-query -W '-f=${Package} ${Version} ${Architecture}\n' gitlab-ce) == "$package" ]] || fail 'Unexpected GitLab CE package version or architecture'
revision=$(docker exec "$container" cat "$rails/REVISION")
[[ $revision == "${source_commit:0:11}" ]] || fail 'Unexpected GitLab FOSS source revision'

# Stage the package beside its destination. A hard link publishes the finished
# archive atomically and refuses to replace an existing output.
stage=$(mktemp -d -- "$(dirname -- "$output")/.forge-stock-ce-assets.XXXXXX")
trap 'rm -rf -- "$stage"' EXIT
bundle=$stage/bundle
mkdir -p -- "$bundle/licenses" "$bundle/provenance"
scope="60 stock assets for README rich, plain, viewer toggle and Markdown highlighting worker with XML and YAML"
if [[ $repository == true && $project == true ]]; then
    jq -sS '.[0] + .[1] + .[2] + .[3] + .[4]' "$manifest" "$script_dir/ce-19.6.2-repository-extra-assets.json" \
        "$script_dir/ce-19.6.2-project-assets.json" "$script_dir/ce-19.6.2-native-page-assets.json" \
        "$script_dir/ce-19.6.2-environment-assets.json" > "$stage/complete.json"
    manifest=$stage/complete.json
    manifest_hash=28ac26460ebda006f3e98713a8f7f21ec469f81c1ff20a765517ad229ddc7b5f
    [[ $(file_hash "$manifest") == "$manifest_hash" ]] || fail 'Stock CE project and repository manifest digest mismatch'
    scope="Stock project, repository, refs, profile, Work Items, merge request, pipeline, job, artifacts and environments assets, maps and locales"
    if [[ $variant == account ]]; then
        jq -sS '.[0] + .[1] + .[2] + .[3]' "$profile_manifest" "$manifest" \
            "$script_dir/ce-19.6.2-account-assets.json" "$script_dir/ce-19.6.2-webhook-assets.json" \
            > "$stage/complete-account.json"
        manifest=$stage/complete-account.json
        manifest_hash=89f0c3cb8a7733e73b5867545fbd2f4a3a522c192c328d23b8b49a60db4597e4
        [[ $(file_hash "$manifest") == "$manifest_hash" ]] || fail 'Stock CE account manifest digest mismatch'
        scope="Stock project, repository, refs, account settings and MFA, Work Items, merge request, pipeline, job, artifacts, environments and webhook assets, maps and locales"
    fi
elif [[ $repository == true ]]; then
    jq -sS '.[0] + .[1]' "$manifest" "$script_dir/ce-19.6.2-repository-extra-assets.json" > "$stage/repository.json"
    manifest=$stage/repository.json
    manifest_hash=f37b7d581f9ba538b2de1d4660432b187e8227962a08f1aec51e18176ef3ba5f
    [[ $(file_hash "$manifest") == "$manifest_hash" ]] || fail 'Stock CE repository manifest digest mismatch'
    scope="Stock repository pages, Blob viewers and syntax highlighting chunks"
elif [[ $project == true ]]; then
    jq -sS '.[0] + .[1]' "$manifest" "$script_dir/ce-19.6.2-project-assets.json" > "$stage/project.json"
    manifest=$stage/project.json
    manifest_hash=37e36f93c7202e629d497f94b4e5ae101d6a7fd38f75d82c63a37f01269ad9de
    [[ $(file_hash "$manifest") == "$manifest_hash" ]] || fail 'Stock CE project manifest digest mismatch'
    scope="Stock Blob and project overview assets, Sprockets and Rspack maps, and packaged locales"
elif [[ $variant == profile ]]; then
    manifest=$profile_manifest
    manifest_hash=$profile_manifest_hash
    scope="Standalone Blob and personal access token assets"
fi

read_package_file() {
    local source=$1 target=$2 limit=$3
    docker exec "$container" sh -ec '
        [ "$(realpath -e -- "$1")" = "$1" ] && [ -f "$1" ] && head -c "$2" -- "$1"
    ' asset-read "$source" "$((limit + 1))" > "$target" || fail "Cannot read package file: $source"
    (( $(wc -c < "$target") <= limit )) || fail "Package file exceeds its limit: $source"
}

asset_rows=$(jq -er 'to_entries[] | [.key, .value.bytes, .value.sha256] | @tsv' "$manifest")
while IFS=$'\t' read -r url size expected; do
    [[ $url =~ ^/assets/([[:alnum:]][[:alnum:]_.-]*/)*[[:alnum:]][[:alnum:]_.-]*\.(js|css|woff2|svg|png)$ ]] || fail "Invalid asset path: $url"
    [[ $size =~ ^[1-9][0-9]{0,6}$ && $expected =~ ^[0-9a-f]{64}$ ]] || fail "Invalid asset size or hash: $url"
    path=${url#/}
    target=$bundle/$path
    mkdir -p -- "${target%/*}"
    read_package_file "$rails/public/$path" "$target" "$size"
    [[ $(wc -c < "$target") -eq $size && $(file_hash "$target") == "$expected" ]] || fail "Package asset digest or size mismatch: $url"
done <<< "$asset_rows"

notice_rows=$stage/notices.jsonl
add_notice() {
    local name=$1 source=$2 limit=$3 target
    target=$bundle/$name
    read_package_file "$source" "$target" "$limit"
    jq -n --arg name "$name" --arg source "$source" --arg sha "$(file_hash "$target")" \
        --argjson bytes "$(wc -c < "$target")" \
        '{key: $name, value: {path_in_package: $source, sha256: $sha, bytes: $bytes}}' >> "$notice_rows"
}
add_notice licenses/OMNIBUS-LICENSE.txt /opt/gitlab/LICENSE $((19 * 1024 * 1024))
add_notice licenses/GITLAB-FOSS-LICENSE.txt /opt/gitlab/LICENSES/gitlab-rails-LICENSE $((64 * 1024))
add_notice provenance/package.json "$rails/package.json" $((128 * 1024))
add_notice provenance/yarn.lock "$rails/yarn.lock" $((2 * 1024 * 1024))
if [[ $project == true ]]; then
    add_notice provenance/sprockets.json "$rails/public/assets/.sprockets-manifest-2e9e4856903db476472ca608eafe255d.json" $((1024 * 1024))
    [[ $(file_hash "$bundle/provenance/sprockets.json") == 7ddea6ff564db1f23a21e7be97d7c28ce6793abf61d61041e4ca4d6e3956e53b ]] || fail 'Unexpected Sprockets manifest'
    add_notice provenance/rspack.json "$rails/public/assets/webpack/manifest.rspack.json" $((1024 * 1024))
    [[ $(file_hash "$bundle/provenance/rspack.json") == 2c034b322f28b187c9bbb40a2dae18e5f7aaace89947eeb1d5b14f61ed535da0 ]] || fail 'Unexpected Rspack manifest'
fi
cp -- "$manifest" "$bundle/provenance/asset-sha256.json"
jq -sS --arg commit "$source_commit" --arg revision "$revision" --arg image "$image" --arg digest "$image_digest" \
    --arg package "$package" --arg manifest "$manifest_hash" --arg scope "$scope" '
    {
        source_commit: $commit, package_revision: $revision, image_id: $image, image_repo_digest: $digest,
        package: $package, asset_manifest_sha256: $manifest,
        scope: $scope,
        release_license_files: from_entries
    }' "$notice_rows" > "$bundle/provenance/provenance.json"
if [[ $variant == account ]]; then
    # Match the entry names to the exact chunks selected from the upstream build.
    jq -S --slurpfile rspack "$bundle/provenance/rspack.json" --slurpfile assets "$manifest" '
        .page_entries = ($rspack[0].assetsByChunkName | to_entries |
            map(select(.key | startswith("pages.")) |
                .value |= map("/assets/webpack/" + .) |
                select(.value | length > 0 and all(.[]; . as $url | $assets[0] | has($url)))) |
            from_entries)
    ' "$bundle/provenance/provenance.json" > "$stage/full.json"
    cmp -s "$stage/full.json" "$script_dir/../src/stock_ce_assets/ce-19.6.2.json" ||
        fail 'Unexpected CE page entries, licenses or dependency metadata'
    mv "$stage/full.json" "$bundle/provenance/provenance.json"
fi

archive=$stage/ce-blob-assets.tar.gz
(
    cd -- "$bundle"
    find assets licenses provenance -type f -print0 | sort -z |
        tar --create --file=- --format=ustar --mtime=@0 --owner=0 --group=0 --numeric-owner --mode=0644 \
            --no-recursion --null --files-from=- | gzip -n -9
) > "$archive"
ln -T -- "$archive" "$output"
sha256sum -- "$output"
