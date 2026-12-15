#!/usr/bin/env bash
source "$(dirname "$0")/env.sh"
base=$(cd "$(dirname "$0")" && pwd)
cd "$FBASE"
scratch=$(mktemp -d "$FBASE/control.XXXXXXXX")
trap 'rm -f -- "$scratch"/observed.{origin,lfs,events,grants}; rmdir "$scratch"' EXIT
for fault in origin lfs grants events; do
    cp observed.{origin,lfs,events,grants} "$scratch/"
    bash "$base/compare.sh" "$scratch"
    case "$fault" in
      origin) echo "$E7_LABEL-ce" >"$scratch/observed.origin" ;;
      lfs) unlink "$scratch/observed.lfs" ;;
      grants) printf '1\t%s\t30\n' "$(jq -er .outsider.username creds.json)" >>"$scratch/observed.grants" ;;
      events) jq '.+.' observed.events >"$scratch/observed.events" ;;
    esac
    if bash "$base/compare.sh" "$scratch" >/dev/null 2>&1; then
        echo "accepted corrupt $fault response" >&2
        exit 1
    fi
    echo "$fault rejected" >&2
done
