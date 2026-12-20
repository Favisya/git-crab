#!/usr/bin/env bash
set -euo pipefail
umask 077
export NODE_EXTRA_CA_CERTS=$E7_CA
if [[ -n ${E8_BROWSER_CPUS:-} ]]; then
    [[ $E8_BROWSER_CPUS =~ ^(0|[1-9][0-9]*),(0|[1-9][0-9]*)$ && ${E8_BROWSER_CPUS%,*} != "${E8_BROWSER_CPUS#*,}" ]] || exit 2
    case $E7_SIDE in
        ce) cpu=${E8_BROWSER_CPUS%,*} ;;
        forge) cpu=${E8_BROWSER_CPUS#*,} ;;
        *) exit 2 ;;
    esac
    exec taskset --cpu-list "$cpu" nice -n 10 node tools/e7/ui.cjs "$1"
fi
exec node tools/e7/ui.cjs "$1"
