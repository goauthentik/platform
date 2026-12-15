#!/usr/bin/env bash
set -euo pipefail

# Undo what postinst added to /etc/nsswitch.conf.
if [ "$1" = "remove" ] && [ -e /etc/nsswitch.conf ]; then
    sed -i --regexp-extended '/^(passwd|group|shadow):/ s/ authentik\b//' /etc/nsswitch.conf
fi

#DEBHELPER#
