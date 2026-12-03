# Android build environment, so the host needs only docker. CI installs the same versions
# on the runner instead (.github/workflows/mobile.yml); keep them in sync.
# linux/amd64: Google ships the NDK and build-tools for x86_64 Linux only.
FROM --platform=linux/amd64 docker.io/library/eclipse-temurin:21-jdk

ARG RUST_VERSION
ENV ANDROID_HOME=/opt/android-sdk \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    CARGO_TERM_COLOR=always
ENV ANDROID_NDK_HOME=${ANDROID_HOME}/ndk/30.0.16248370 \
    PATH=/usr/local/cargo/bin:${ANDROID_HOME}/cmdline-tools/latest/bin:${PATH}

RUN apt-get update && \
    apt-get install -y --no-install-recommends build-essential cmake curl git make unzip && \
    rm -rf /var/lib/apt/lists/*

RUN curl -fsSL -o /tmp/clt.zip https://dl.google.com/android/repository/commandlinetools-linux-17093898_latest.zip && \
    mkdir -p ${ANDROID_HOME}/cmdline-tools && \
    unzip -q /tmp/clt.zip -d ${ANDROID_HOME}/cmdline-tools && \
    mv ${ANDROID_HOME}/cmdline-tools/cmdline-tools ${ANDROID_HOME}/cmdline-tools/latest && \
    rm /tmp/clt.zip && \
    yes | sdkmanager --licenses > /dev/null && \
    sdkmanager "platform-tools" "platforms;android-37.2" "build-tools;36.0.0" "ndk;30.0.16248370"

RUN curl https://sh.rustup.rs -sSf | sh -s -- -y --profile minimal --default-toolchain "${RUST_VERSION}" && \
    rustup target add aarch64-linux-android x86_64-linux-android && \
    cargo install --locked cargo-ndk@4.1.2 && \
    rm -rf ${CARGO_HOME}/registry
