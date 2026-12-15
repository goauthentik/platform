#!/usr/bin/env bash
set -euo pipefail

if [ "$1" = "remove" ]; then
    systemctl disable --now 'ak-sysd.service' >/dev/null || true
fi

#DEBHELPER#
