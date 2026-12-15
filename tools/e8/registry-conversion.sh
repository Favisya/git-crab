# shellcheck shell=bash
# Source this in an E8 importer. This profile has one private project with
# one generic payload and one single-platform image per package version.
source "$(dirname "${BASH_SOURCE[0]}")/../e7/registry-service.sh"

registry_target() {
    side=$1 port=$2 base=$3 E7_RUN=$4 registry_url=http://127.0.0.1:$2
    [[ $base =~ ^http://127\.0\.0\.1:[0-9]+$ && $port =~ ^[0-9]+$ ]]
    [[ $E7_RUN =~ ^/[a-zA-Z0-9._/-]+$ ]]
    root=$E7_RUN/$side
    service=$root/registry
    mkdir -pm700 "$root"
}

# Read only the registry subtree. Never install an issuer private key from the other stack.
registry_stage() {
    local archive=$1 path=$2 issuer=$3 stage tree repo links digest ref tag count size
    [[ $path =~ ^[a-zA-Z0-9_-]+/e7[a-f0-9]{8}-registry$ ]]
    stage=$(mktemp -d "$root/stage.XXXXXXXX")
    tar -xf "$archive" -C "$stage" --no-same-owner registry/blobs
    tree=$stage/registry/blobs/docker/registry/v2
    [[ -z $(find "$tree" ! -type d ! -type f -print -quit) ]]
    repo=$tree/repositories/$path
    links=$repo/_manifests/tags
    [[ -d $links && $(find "$tree/repositories" -name _manifests | wc -l) == 1 ]]
    # Compare every object to its content address, then check every tag and descriptor.
    (cd "$tree" && find blobs -type f -name data | awk -F/ '{print $4 "  " $0}' | sha256sum --quiet -c -)
    for ref in "$links"/*/current/link; do
        digest=$(<"$ref")
        tag=${ref#"$links/"}
        tag=${tag%/current/link}
        [[ $tag =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && $digest =~ ^sha256:[a-f0-9]{64}$ ]]
        [[ $(<"$links/$tag/index/sha256/${digest:7}/link") == "$digest" ]]
        [[ $(<"$repo/_manifests/revisions/sha256/${digest:7}/link") == "$digest" ]]
        printf '%s\t%s\n' "$tag" "$digest"
        [[ -s $tree/blobs/sha256/${digest:7:2}/${digest:7}/data ]]
    done > "$stage/tags"
    cut -f1 "$stage/tags" | LC_ALL=C sort | cmp "$root/versions" - >&2
    count=$(wc -l < "$stage/tags")
    # Each version has three distinct data files, three manifest links and two blob links.
    [[ $(find "$tree" -type f | wc -l) == $((8 * count)) ]]
    while read -r tag digest; do
        cat "$tree/blobs/sha256/${digest:7:2}/${digest:7}/data"
        echo
    done < "$stage/tags" | jq -er '
        if .schemaVersion==2 and .mediaType=="application/vnd.oci.image.manifest.v1+json"
        and (.layers|length)==1 then (.config,.layers[0]) |
        [.digest,.size] | @tsv else error("unsupported OCI manifest") end' > "$stage/objects"
    [[ $(wc -l < "$stage/objects") == $((2 * count)) ]]
    while read -r digest size; do
        [[ $digest =~ ^sha256:[a-f0-9]{64}$ && $size =~ ^[0-9]+$ ]]
        [[ $(<"$repo/_layers/sha256/${digest:7}/link") == "$digest" ]]
        ref=$tree/blobs/sha256/${digest:7:2}/${digest:7}/data
        [[ -s $ref && $(stat -c%s "$ref") == "$size" ]]
    done < "$stage/objects"
    if [[ ! -d $service ]]; then
        registry_configure "$side" "$port" "$base" "$issuer"
    fi
    if [[ -d $service/blobs ]]; then
        # Registry creates runtime lockfiles outside the versioned content tree.
        diff -qr "$service/blobs/docker/registry/v2" "$tree" >&2
    else
        mv -T "$stage/registry/blobs" "$service/blobs"
    fi
    cp "$stage/tags" "$root/tags"
    printf '%s\n' "$path" > "$root/path"
}

registry_start_restored() {
    [[ -s $root/tags && -s $root/files && -d $service/blobs ]]
    registry_check_binary
    registry_serve "$side" "$port" "$base"
    jq -cn --arg url "$registry_url" '{url:$url}'
}

registry_request() {
    local expect=$1 url=$2 auth=$3 status
    shift 3
    status=$(curl -qsS --noproxy '*' --max-time 30 --header @- -o "$reply" -w '%{http_code}' "$url" "$@" <<<"$auth")
    if [[ $expect != "$status" ]]; then
        echo "Expected $expect for ${url%%\?*}, got $status" >&2
        return 1
    fi
}

registry_verify() {
    local creds=$1 id=$2 reply path role basic tag digest jwt image ref name url
    [[ $id =~ ^[1-9][0-9]*$ ]]
    path=$(<"$root/path")
    image=$registry_url/v2/$path
    reply=$(mktemp "$root/reply.XXXXXXXX")
    declare -A token bearer
    for role in reporter outsider; do
        token[$role]="PRIVATE-TOKEN: $(jq -er --arg r "$role" '.[$r].token' "$creds")"
        basic=$(jq -er --arg r "$role" '.[$r]|[.username,.token]|join(":")|@base64' "$creds")
        registry_request 200 "$base/jwt/auth?service=container_registry&scope=repository:$path:pull,push" "Authorization: Basic $basic"
        bearer[$role]="Authorization: Bearer $(jq -er .token "$reply")"
        : > "$reply"
    done
    # Compare all migrated bytes through the installed registry and package API.
    jwt=${bearer[reporter]}
    while read -r tag digest; do
        url=$base/api/v4/projects/$id/packages/generic/demo/$tag/payload.bin
        registry_request 200 "$url" "${token[reporter]}"
        echo "$digest  $reply" | sha256sum --quiet -c -
        registry_request 200 "$image/manifests/$tag" "$jwt" -H 'Accept: application/vnd.oci.image.manifest.v1+json'
        digest=$(awk -v v="$tag" '$1==v{print $2}' "$root/tags")
        echo "${digest#sha256:}  $reply" | sha256sum --quiet -c -
        for name in .config.digest '.layers[0].digest'; do
            ref=$(jq -er "$name" "$service/blobs/docker/registry/v2/blobs/sha256/${digest:7:2}/${digest:7}/data")
            registry_request 200 "$image/blobs/$ref" "$jwt"
            echo "${ref#sha256:}  $reply" | sha256sum --quiet -c -
        done
    done < "$root/files"
    registry_request 401 "$image/blobs/uploads/" "$jwt" -d ''
    tag=$(tail -1 "$root/files" | cut -f1)
    registry_request 401 "$image/manifests/$tag" "${bearer[outsider]}" -H 'Accept: application/vnd.oci.image.manifest.v1+json'
    registry_request 401 "$image/blobs/$ref" "${bearer[outsider]}"
    registry_request 404 "$url" "${token[outsider]}"
    url=$base/api/v4/projects/$id/packages/generic/demo/9.0.0/denied.bin
    registry_request 403 "$url" "${token[reporter]}" -X PUT --data-binary denied
    registry_request 404 "$url" "${token[reporter]}"
    jq -cn --argjson count "$(wc -l < "$root/files")" --arg digest "$(cat "$root/files" "$root/tags" | sha256sum | cut -d' ' -f1)" \
        '{complete:true,packages:$count,manifests:$count,configs:$count,layers:$count,inventory_sha256:$digest,
          reporter_publish:{generic:403,oci:401},outsider_read:{generic:404,oci:401}}'
}
