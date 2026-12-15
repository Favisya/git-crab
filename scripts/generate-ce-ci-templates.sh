#!/usr/bin/env bash
set -euo pipefail

revision=1d622aeef067af01274e9569ac3760c8c15c7e1d
source=lib/gitlab/ci/templates
upstream=
output="$(cd -- "$(dirname -- "$0")/.." && pwd)/src/ci/ce-ci-templates.zip"

usage() {
    printf 'Usage: %s <gitlab-checkout> [--output FILE]\n' "${0##*/}"
}

while (( $# )); do
    case "$1" in
        -h|--help) usage; exit ;;
        --output) output=${2:?Missing output path}; shift ;;
        --output=*) output=${1#--output=} ;;
        *)
            if [[ -n "$upstream" || "$1" == -* ]]; then
                usage >&2
                exit 2
            fi
            upstream=$1
            ;;
    esac
    shift
done
if [[ -z "$upstream" || -z "$output" ]]; then
    usage >&2
    exit 2
fi
[[ "$output" == /* ]] || output="$PWD/$output"

export LC_ALL=C TZ=UTC
unset TAR_OPTIONS ZIP ZIPOPT
scratch=$(mktemp -d -- "$(dirname -- "$output")/.ce-ci-templates.XXXXXXXX")
trap 'rm -r -- "$scratch"' EXIT

git -C "$upstream" archive --output="$scratch/source.tar" "$revision" -- "$source" LICENSE
tar -xf "$scratch/source.tar" -C "$scratch"
mv -- "$scratch/LICENSE" "$scratch/$source/LICENSE"
cd -- "$scratch/$source"
find . -name '*.gitlab-ci.yml' -printf '%P\0' | sort -z > "$scratch/paths"
mapfile -d '' -t templates < "$scratch/paths"
if (( ${#templates[@]} == 0 )); then
    printf 'No CI templates found in GitLab %s\n' "$revision" >&2
    exit 1
fi

entries=(LICENSE "${templates[@]}")
for entry in "${entries[@]}"; do
    if [[ ! -f "$entry" || -L "$entry" ]] || (( $(wc -c < "$entry") > 256 * 1024 )); then
        printf 'Unexpected template or license file: %s\n' "$entry" >&2
        exit 1
    fi
done

chmod -- 600 "${entries[@]}"
touch -t 198001010000.00 -- "${entries[@]}"
zip -q -X -6 "$scratch/archive.zip" -- "${entries[@]}"
chmod -- 644 "$scratch/archive.zip"
mv -fT -- "$scratch/archive.zip" "$output"
