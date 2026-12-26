#!/bin/bash
# libnss and libpam also record coverage in processes of other users.
mkdir -p /var/lib/ak-coverage
chmod 0777 /var/lib/ak-coverage
dpkg-reconfigure openssh-server
exec /lib/systemd/systemd
