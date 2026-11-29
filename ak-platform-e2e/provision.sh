#!/bin/sh
# Turns a fresh images.linuxcontainers.org Ubuntu VM into the e2e base image.
# The debs are in /root; PROFILE_DIR is where instrumented code writes coverage.
set -eu
step() { echo "== $(date +%T) $*"; }

step "quiesce package managers"
# First boot runs cloud-init, apt timers, unattended-upgrades and (desktop)
# packagekit, all of which hold the apt lock.
if command -v cloud-init >/dev/null; then cloud-init status --wait || true; fi
systemctl mask --now apt-daily.timer apt-daily-upgrade.timer apt-daily.service \
  apt-daily-upgrade.service unattended-upgrades.service packagekit.service 2>/dev/null || true
while fuser /var/lib/dpkg/lock-frontend /var/lib/apt/lists/lock >/dev/null 2>&1; do sleep 2; done

step "coverage drop-ins"
# Before install, so the postinst restart already uses them. `%%p` is
# systemd's escape for a literal `%p` (the PID, for LLVM).
mkdir -p -m 1777 "$PROFILE_DIR"
for unit in ak-sysd ak-agent; do
  mkdir -p "/etc/systemd/system/$unit.service.d"
  printf '[Service]\nEnvironment=LLVM_PROFILE_FILE=%s/%s-%%%%p.profraw\n' "$PROFILE_DIR" "$unit" \
    >"/etc/systemd/system/$unit.service.d/coverage.conf"
done
printf '[Service]\nEnvironment=HOME=/root\n' >/etc/systemd/system/ak-agent.service.d/home.conf

step "install packages"
apt-get -o Acquire::Retries=3 update
# cloud-init: desktop images lack it; with it, Incus configures network and
# hostname on each test VM's first boot.
DEBIAN_FRONTEND=noninteractive apt-get -o Acquire::Retries=3 install -y \
  pamtester openssh-server cloud-init /root/*.deb

step "install incus-agent"
# So it reports the VM's addresses to Incus. 9p share first, else the
# agent:config CD-ROM, like Incus' own loader.
mkdir -p /run/incus-agent-src
mount -t 9p config /run/incus-agent-src -o ro,access=0,trans=virtio ||
  mount -o ro /dev/disk/by-label/incus-agent /run/incus-agent-src
(cd /run/incus-agent-src && ./install.sh)
umount /run/incus-agent-src

step "configure"
cp /etc/systemd/user/ak-agent.service /usr/lib/systemd/system
systemctl daemon-reload
systemctl enable ak-agent serial-getty@ttyS0.service
# Desktop images hand the NIC to NetworkManager, so networkd's wait-online
# has nothing to wait for and holds network-online.target for its full 2min
# timeout, and with it GDM, the boot splash and the serial getty.
if systemctl is-enabled -q NetworkManager.service 2>/dev/null; then
  systemctl mask systemd-networkd-wait-online.service
fi
sed -i 's/false/true/g' /etc/authentik/config.json
sed -i 's/pam_authentik.so/pam_authentik.so debug/g' /etc/pam.d/*
# The image ships without host keys; each machine makes its own at boot.
mkdir -p /etc/systemd/system/ssh.service.d
printf '[Service]\nExecStartPre=\nExecStartPre=/usr/bin/ssh-keygen -A\nExecStartPre=/usr/sbin/sshd -t\n' \
  >/etc/systemd/system/ssh.service.d/host-keys.conf

step "clean up"
systemctl stop ak-sysd ak-agent
rm -f /root/*.deb "$PROFILE_DIR"/* /etc/ssh/ssh_host_*
truncate -s 0 /etc/machine-id
cloud-init clean --logs
step done
