#!/usr/bin/env bash
set -euo pipefail

if [ "$1" = "remove" ] || [ "$1" = "purge" ]; then
    systemctl --system daemon-reload >/dev/null || true
fi

#DEBHELPER#
