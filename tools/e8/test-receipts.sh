#!/usr/bin/env bash
# Run against a completed conversion. All mutations are in-memory copies.
set -euo pipefail
: "${E8_LAB:?paired lab path}"
check() {
    jq -e --slurpfile ce "$E8_LAB/reverse/proof.json" --slurpfile forge /dev/stdin \
        -f tools/e8/reconciliation.jq "$E8_LAB/a/results/input.json" >/dev/null
}
receipt=$E8_LAB/converted/proof.json
check < "$receipt"
for fault in '.ci.queues.ready+=1' '.grants-=1' '.source_sha256=""' '.registry.layers-=1' \
    '.registry.inventory_sha256="f"' '.ci.supplemented=1' '.links.unvalidated+=1' '.ci.indexes_preserved-=1'; do
    changed=$(jq -ce "$fault" "$receipt")
    if check <<< "$changed" 2>/dev/null; then
        echo "Accepted corrupted receipt: $fault" >&2
        exit 1
    fi
done
for fault in '.data.pushes-=1' '.data.queues.measured=0'; do
    if jq -ce "$fault" "$E8_LAB/reverse/proof.json" |
        jq -e --slurpfile ce /dev/stdin --slurpfile forge "$receipt" \
            -f tools/e8/reconciliation.jq "$E8_LAB/a/results/input.json" >/dev/null 2>&1; then
        echo "Accepted corrupted receipt: $fault" >&2
        exit 1
    fi
done
echo "Intact receipts passed and ten corrupted receipts were rejected."
