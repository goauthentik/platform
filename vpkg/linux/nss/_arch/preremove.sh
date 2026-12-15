#!/usr/bin/env bash
# Sourced by pacman, see sysd/_arch/postinstall.sh.
# Undo what postinstall added to /etc/nsswitch.conf.
if [ -e /etc/nsswitch.conf ]; then
    sed -i --regexp-extended '/^(passwd|group|shadow):/ s/ authentik\b//' /etc/nsswitch.conf
fi
