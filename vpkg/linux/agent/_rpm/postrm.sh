#!/usr/bin/env bash
set -euo pipefail

# Shared by authentik-agent and authentik-agent-desktop. Only on removal, and not
# when switching between the two (the other one still ships the module).
policy=/usr/share/selinux/packages/targeted/authentik_agent.pp
if [ "$1" == 0 ] && [ ! -e "$policy" ] && command -v semodule >/dev/null 2>&1; then
    semodule -X 200 -r authentik_agent >/dev/null 2>&1 || true
fi
