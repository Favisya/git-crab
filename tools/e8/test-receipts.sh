#!/usr/bin/env bash
# Run against a completed conversion. All mutations are in-memory copies.
set -euo pipefail
: "${E8_LAB:?paired lab path}"
input=$E8_LAB/a/results/input.json
reverse=$E8_LAB/reverse/proof.json
check() {
    jq -e --slurpfile ce "$reverse" --slurpfile forge /dev/stdin \
        -f tools/e8/reconciliation.jq "$input" >/dev/null
}
receipt=$E8_LAB/converted/proof.json
check < "$receipt"
rejected=0
for fault in '.ci.queues.ready+=1' '.grants-=1' '.source_sha256=""' '.registry.layers-=1' \
    '.registry.inventory_sha256="f"' '.ci.supplemented=1' '.links.unvalidated+=1' '.ci.indexes_preserved-=1'; do
    changed=$(jq -ce "$fault" "$receipt")
    if check <<< "$changed" 2>/dev/null; then
        echo "Accepted corrupted receipt $fault" >&2
        exit 1
    fi
    ((++rejected))
done
for fault in '.data.pushes-=1' '.data.queues.measured=0'; do
    changed=$(jq -ce "$fault" "$reverse")
    if jq -e --slurpfile ce /dev/stdin --slurpfile forge "$receipt" \
            -f tools/e8/reconciliation.jq "$input" <<< "$changed" >/dev/null 2>&1; then
        echo "Accepted corrupted receipt $fault" >&2
        exit 1
    fi
    ((++rejected))
done
if jq -e '.rounds.A.state.forge.supplemental | has("standalone_push")' "$input" >/dev/null; then
    for fault in 'del(.ce.supplemental.standalone_push)' 'del(.forge.supplemental.standalone_push)' \
        '.ce.supplemental.standalone_push.sha=""' '.forge.supplemental.standalone_push.branch="main"' \
        '.ce.supplemental.standalone_push.iid=1' '.forge.supplemental.standalone_push.source="api"' \
        '.ce.supplemental.standalone_push.deliveries=2' '.forge.supplemental.standalone_push.passed=false'; do
        changed=$(jq -ce ".rounds.A.state |= ($fault)" "$input")
        if jq -e --slurpfile ce "$reverse" --slurpfile forge "$receipt" \
                -f tools/e8/reconciliation.jq <<< "$changed" >/dev/null 2>&1; then
            echo "Accepted corrupt CI push evidence $fault" >&2
            exit 1
        fi
        ((++rejected))
    done
fi
echo "Intact receipts passed and $rejected corrupted inputs were rejected."
