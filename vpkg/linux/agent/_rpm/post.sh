#!/usr/bin/env bash
set -euo pipefail

# Load the SELinux policy module, then relabel agent data directories created
# before it existed. Loaded even when SELinux is disabled, so it is in place
# once it is enabled.
if command -v semodule >/dev/null 2>&1; then
    semodule -X 200 -i /usr/share/selinux/packages/targeted/authentik_agent.pp \
        || echo "Failed to load the authentik agent SELinux module."
    if selinuxenabled 2>/dev/null; then
        restorecon -R /home/*/.local/share/authentik /root/.local/share/authentik 2>/dev/null || true
    fi
fi

# Enable for every user: there is no user session to enable it in during install.
systemctl --global enable 'ak-agent.service' >/dev/null || true
