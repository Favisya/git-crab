#!/usr/bin/env bash
# From the CE 19.6.2 captures described in tests/compat/README.md (docs/GitLab-LICENSE).
# bash tools/e8/contract-ids.sh "$OUT/graphql-catalog.json" "$QA_OUT" | cmp - tests/fixtures/ce-19.6.2/ce-19.6.2-contract-ids.json
set -euo pipefail
graphql=${1:?path to graphql-catalog.json}
qa=${2:?directory containing api.metadata.json and browser_ui.metadata.json}

verify() {
    if [[ $(sha256sum < "$1" | cut -d' ' -f1) != "$2" ]]; then
        echo "Unexpected CE inventory digest for $1" >&2
        exit 1
    fi
}
verify "$graphql" "$(jq -er .catalog_sha256 tests/fixtures/ce-19.6.2/ce-graphql-19.6.2.json)"
for suite in api browser_ui; do
    verify "$qa/$suite.metadata.json" "$(jq -er --arg suite "$suite" \
        '.declaration_sources[$suite].extended_metadata_sha256' tests/fixtures/ce-19.6.2/ce-qa-19.6.2.json)"
done

jq -e --slurpfile api "$qa/api.metadata.json" --slurpfile browser "$qa/browser_ui.metadata.json" '
    {
        graphql_operations: ([.operations[].name] | sort),
        graphql_roots: ([("Query." + .roots.query[].name),
                         ("Mutation." + .roots.mutation[].name),
                         ("Subscription." + .roots.subscription[].name)] | sort),
        qa: ([$api[0][].id, $browser[0][].id] | sort)
    }
' "$graphql"
