#!/usr/bin/env bash
set -euo pipefail
umask 077
export NODE_EXTRA_CA_CERTS=$E7_CA
exec node tools/e7/ui.cjs "$1"
