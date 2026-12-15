#!/usr/bin/env bash
set -euo pipefail

# Only on removal, not on upgrade.
if [ "$1" == 0 ]; then
    systemctl disable --now 'ak-sysd.service' >/dev/null || true
fi
