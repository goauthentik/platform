ARG UBUNTU_VERSION=24.04
FROM xghcr.io/goauthentik/platform-test:local-${UBUNTU_VERSION}

ARG AK_PLATFORM_VER
ARG AK_PLATFORM_ARCH

RUN --mount=type=bind,target=/build/bin,src=./bin \
    # apt, unlike dpkg -i, also installs the packages' dependencies (e.g. libtss2).
    apt-get update && \
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        /build/bin/sysd/authentik-sysd_${AK_PLATFORM_VER}_${AK_PLATFORM_ARCH}.deb \
        /build/bin/cli/authentik-cli_${AK_PLATFORM_VER}_${AK_PLATFORM_ARCH}.deb \
        /build/bin/agent/authentik-agent_${AK_PLATFORM_VER}_${AK_PLATFORM_ARCH}.deb \
        /build/bin/nss/libnss-authentik_${AK_PLATFORM_VER}_${AK_PLATFORM_ARCH}.deb \
        /build/bin/pam/libpam-authentik_${AK_PLATFORM_VER}_${AK_PLATFORM_ARCH}.deb && \
    rm -rf /var/lib/apt/lists/* && \
    mkdir -p /etc/systemd/system/ak-sysd.service.d && \
    mkdir -p /etc/systemd/system/ak-agent.service.d && \
    mkdir -p /tmp/ak-coverage/rs && \
    printf '[Service]\nEnvironment="LLVM_PROFILE_FILE=/tmp/ak-coverage/rs/ak-sysd-%%p.profraw"\n' > /etc/systemd/system/ak-sysd.service.d/coverage.conf && \
    cp /etc/systemd/user/ak-agent.service /usr/lib/systemd/system && \
    printf '[Service]\nEnvironment="LLVM_PROFILE_FILE=/tmp/ak-coverage/rs/ak-agent-%%p.profraw"\nEnvironment="HOME=/root"\n' > /etc/systemd/system/ak-agent.service.d/coverage.conf && \
    sed -i 's/false/true/g' /etc/authentik/config.json && \
    sed -i 's/pam_authentik.so/pam_authentik.so debug/g' /etc/pam.d/* && \
    systemctl enable ak-agent && \
    rm -f /etc/machine-id && \
    rm -f /etc/ssh/ssh_host_*

COPY ./containers/e2e/entrypoint.sh /bin/entrypoint.sh

ENTRYPOINT [ "/bin/entrypoint.sh" ]
