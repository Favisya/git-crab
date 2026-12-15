#!/usr/bin/env bash
# Compare independently captured CE responses and Forge data. Fault injection
# operates on copies of the responses and never affects live project access.
source "$(dirname "$0")/env.sh"
cd "${1:-$FBASE}"
[[ $(<observed.origin) == "$E7_LABEL-forge" && $(<observed.origin) == "$(<"$FBASE/origin")" ]]
[[ -s observed.lfs && $(sha256sum <observed.lfs |cut -d' ' -f1) == "$(<"$FBASE/source.lfs")" ]]
cmp "$FBASE/source.grants" observed.grants >&2
jq -e --slurpfile p "$FBASE/queue-plan" 'length==1 and
   .[0].request_headers["Idempotency-Key"]==$p[0].event.request_headers["Idempotency-Key"] and
   .[0].request_data==$p[0].event.request_data' observed.events >/dev/null
