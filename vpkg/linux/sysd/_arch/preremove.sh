#!/usr/bin/env bash
# Sourced by pacman, see postinstall.sh.
systemctl disable --now 'ak-sysd.service' >/dev/null || true
