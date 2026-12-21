#!/usr/bin/env bash
# Check before starting a workload or writing to either disposable database.
for script in tools/ce/qa/{qa_hooks,qa_preload_user}.rb \
              tools/ce/migration/{forward-destinations,reverse-ci,reverse-registry,versions}.rb; do
    if [[ ! -r $script ]]; then
        echo "Missing $script. Run 'git submodule update --init tools/ce' from the GitCrab root." >&2
        exit 1
    fi
done
