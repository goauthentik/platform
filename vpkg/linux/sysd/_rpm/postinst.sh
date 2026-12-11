#!/usr/bin/env bash
set -euo pipefail

# Load the SELinux policy module, then relabel what rpm installed before the
# module's file contexts existed. Loaded even when SELinux is disabled, so it is
# in place once it is enabled.
if command -v semodule >/dev/null 2>&1; then
    semodule -X 200 -i /usr/share/selinux/packages/targeted/authentik.pp \
        || echo "Failed to load the authentik SELinux module."
    if selinuxenabled 2>/dev/null; then
        restorecon -R /usr/bin/ak-sysd /run/authentik 2>/dev/null || true
    fi
fi

if [ "$1" == 1 ]; then
    systemctl --system daemon-reload >/dev/null || true
    systemctl enable --now 'ak-sysd.service' >/dev/null || true
    systemctl restart 'sshd' >/dev/null || true
else
    # Restart into the new binary (and SELinux domain).
    systemctl try-restart 'ak-sysd.service' >/dev/null || true
fi

# Browsers keep their native messaging host running, so they'd keep using the old
# binary until restarted. The extension reconnects by itself and starts the new one.
# Matched by path, as Linux truncates process names to 15 characters.
pkill -f '^/usr/bin/ak-browser-support' || true
