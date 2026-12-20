.SHELLFLAGS += -x -e
SHELL = /bin/bash
PWD = $(shell pwd)
UID = $(shell id -u)
GID = $(shell id -g)
VERSION = 0.81.0
VERSION_HASH = $(shell git rev-parse HEAD)
VERSION_TAG = $(shell git tag --points-at HEAD)
ifeq ($(CI),true)
	ifeq ($(AK_IS_RELEASE),true)
		VERSION_PKG = ${VERSION}
	else
		VERSION_PKG = ${VERSION}+ak-${shell git rev-parse HEAD | head -c 8}-$(GITHUB_RUN_ID)
	endif
else
	VERSION_PKG = ${VERSION}
endif
VERSION_TS = $(shell date +%s)
# Ubuntu release the e2e test machine is built from. The full set under test is
# enumerated in .github/workflows/test.yml's e2e matrix.
UBUNTU_VERSION ?= 24.04
export AK_E2E_UBUNTU_VERSION := $(UBUNTU_VERSION)
PLATFORM := $(shell bash -c "uname -o | tr '[:upper:]' '[:lower:]'")
ifeq ($(OS),Windows_NT)
ARCH := $(PROCESSOR_ARCHITEW6432)
else ifeq ($(PLATFORM),gnu/linux)
ARCH := $(shell dpkg-architecture -q DEB_BUILD_ARCH)
else
ARCH := $(shell uname -p)
endif

TOP = $(dir $(abspath $(lastword $(MAKEFILE_LIST))))
PROTO_DIR := "${TOP}/protobuf"

RUST_BUILD_FLAGS ?=
DOCKER_BUILDER_IMAGE ?= authentik/ak-builder
CARGO_CRATE_DIR := $(subst $(TOP),,$(CURDIR))

ifneq ($(LOCAL_WORKSPACE),)
CONTAINER_TOP := ${LOCAL_WORKSPACE}
else
CONTAINER_TOP := ${TOP}
endif

UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Darwin)
	SED_INPLACE = /usr/bin/sed -i ''
else
	SED_INPLACE = sed -i
endif

define cargo_build_local
RUSTFLAGS="$(RUST_BUILD_FLAGS)" \
		AK_VERSION=${VERSION} \
		AK_BUILDHASH=${VERSION_HASH} \
		AK_TAG=${VERSION_TAG} \
		cargo build \
		--target-dir $(TOP)cache/shared \
		--verbose \
		--release $(2)
endef

ifeq ($(PLATFORM),gnu/linux)
# In CI, share the runner's cargo registry with the builder container so the
# registry restored by actions/cache is used (and refilled) instead of the
# image's empty CARGO_HOME. Not locally: the container runs as root and would
# leave root-owned files in the developer's ~/.cargo.
ifeq ($(CI),true)
CARGO_BUILD_CI_VOLUMES := \
		--volume "$(HOME)/.cargo/registry:/usr/local/cargo/registry" \
		--volume "$(HOME)/.cargo/git:/usr/local/cargo/git"
endif
define cargo_build
	mkdir -p "$(HOME)/.cargo/registry" "$(HOME)/.cargo/git"
	docker run --rm \
		-i \
		--volume "$(CONTAINER_TOP):/workspace" \
		$(CARGO_BUILD_CI_VOLUMES) \
		--workdir "/workspace/$(CARGO_CRATE_DIR)" \
		--env RUSTFLAGS="$(RUST_BUILD_FLAGS)" \
		--env AK_VERSION="${VERSION}" \
		--env AK_BUILDHASH="${VERSION_HASH}" \
		--env AK_TAG="${VERSION_TAG}" \
		$(DOCKER_BUILDER_IMAGE) \
		cargo build \
			--target-dir /workspace/cache/shared \
			--verbose \
			--release
endef
else
define cargo_build
RUSTFLAGS="$(RUST_BUILD_FLAGS)" \
		AK_VERSION=${VERSION} \
		AK_BUILDHASH=${VERSION_HASH} \
		AK_TAG=${VERSION_TAG} \
		cargo build \
		--target-dir $(TOP)cache/shared \
		--verbose \
		--release $(2)
endef
endif

define cargo_test
	mkdir -p "${TOP}/cache"
	RUSTFLAGS="$(RUST_BUILD_FLAGS)" \
		cargo llvm-cov \
			--no-report \
			--ignore-filename-regex generated \
			nextest -p $(1) $(2) \
				--no-tests pass \
				--no-fail-fast
	RUSTFLAGS="$(RUST_BUILD_FLAGS)" \
		cargo llvm-cov report \
			--codecov \
			--ignore-filename-regex generated \
			--output-path "${TOP}/cache/llvm-cov-target.json"
	RUSTFLAGS="$(RUST_BUILD_FLAGS)" \
		cargo llvm-cov report \
			--html \
			--ignore-filename-regex generated \
			--output-dir "${TOP}/cache/llvm-cov-html/"
endef

define rs_e2e_coverage_convert
	mkdir -p "${PWD}/cache"
	PROFRAW_FILES=$$(find "${PWD}/ak-platform-e2e/coverage/rs" -name '*.profraw' 2>/dev/null | tr '\n' ' '); \
	if [ -z "$$PROFRAW_FILES" ]; then \
		echo "No Rust profraw files found in ak-platform-e2e/coverage/rs, creating empty coverage file"; \
		touch "${PWD}/cache/rs-e2e-coverage.lcov"; \
	else \
		HOST=$$(rustc -vV 2>/dev/null | awk '/^host:/{print $$2}'); \
		TOOLCHAIN=$$(rustup show active-toolchain 2>/dev/null | awk '{print $$1}'); \
		LLVM_DIR=$$(rustup show home 2>/dev/null)/toolchains/$$TOOLCHAIN/lib/rustlib/$$HOST/bin; \
		$$LLVM_DIR/llvm-profdata merge -sparse $$PROFRAW_FILES \
			-o "${PWD}/cache/rs-e2e-merged.profdata"; \
		OBJECTS=""; \
		for bin in "${PWD}/bin/cli/ak" "${PWD}/bin/agent/ak-agent" "${PWD}/bin/sysd/ak-sysd" \
				"${PWD}/bin/nss/libnss_authentik.so" "${PWD}/bin/pam/libpam_authentik.so"; do \
			if [ -f "$$bin" ]; then OBJECTS="$$OBJECTS -object $$bin"; fi; \
		done; \
		if [ -z "$$OBJECTS" ]; then \
			echo "No instrumented Rust binaries found in bin/, creating empty coverage file"; \
			touch "${PWD}/cache/rs-e2e-coverage.lcov"; \
		else \
			$$LLVM_DIR/llvm-cov export \
				-format=lcov \
				-instr-profile="${PWD}/cache/rs-e2e-merged.profdata" \
				$$OBJECTS \
				-ignore-filename-regex='generated|\.cargo' \
				> "${PWD}/cache/rs-e2e-coverage.lcov"; \
		fi; \
	fi
endef

TME := docker exec authentik-platform_devcontainer-test-machine-1

define sentry_upload_symbols
	npx @sentry/cli debug-files upload \
		--auth-token ${SENTRY_AUTH_TOKEN} \
		--include-sources \
		--org authentik-security-inc \
		--project platform \
		$(1)
endef

define sign_binary
	smctl keypair ls
	smctl sign \
		--keypair-alias=key_1504090127 \
		--simple \
		--verbose \
		--input $(1)
endef

define nfpm_package
	VERSION_PKG=${VERSION_PKG} ARCH=${ARCH} \
		nfpm \
			package \
			-p deb \
			-t ${TOP}/bin/$(2) \
			-f $(1)
	VERSION_PKG=${VERSION_PKG} ARCH=${ARCH} \
		nfpm \
			package \
			-p rpm \
			-t ${TOP}/bin/$(2) \
			-f $(1)
	# pacman's pkgver must not contain '-'
	VERSION_PKG=$(subst -,.,${VERSION_PKG}) ARCH=${ARCH} \
		nfpm \
			package \
			-p archlinux \
			-t ${TOP}/bin/$(2) \
			-f $(1)
endef

define _target_template
.PHONY: $(1)/%
$(1)/%:
	"$(MAKE)" -C "${TOP}/$(1)" $$*
endef
