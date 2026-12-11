#!/usr/bin/env bash
set -euo pipefail

# Only on removal, not on upgrade.
if [ "$1" == 0 ] && command -v semodule >/dev/null 2>&1; then
    semodule -X 200 -r authentik >/dev/null 2>&1 || true
fi
