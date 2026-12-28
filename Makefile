.PHONY: all clean gen help lint lint-fix lint-shellcheck test-integration test-e2e test-e2e-ci test-e2e-pkg-ci bump

include common.mk

CARGO := cargo
TEST_COUNT = 1
GO_TEST_FLAGS =
TEST_OUTPUT = ${PWD}/.test-output
PROTO_OUT := "${PWD}/ak-platform/src/generated"

# Public client API of ak-agent / ak-agent-desktop.
API_PROTOS := agent.proto agent_auth.proto agent_cache.proto agent_ctrl.proto ping.proto
API_GO_MODULE := github.com/goauthentik/platform/api/go
API_PY_PKG := ${PWD}/api/python/authentik_agent_api

TARGETS := ak-pam ak-nss ak-browser-support ak-cli ak-agent-desktop ak-agent-desktop-gtk ak-agent-desktop-macos ak-agent-desktop-winui ak-agent browser-ext ee/psso ee/wcp vpkg/macos vpkg/windows vpkg/linux containers/selenium containers/test containers/e2e containers/ssh ak-platform ak-platform-authz-polkit ak-sysd

all: clean gen  ## Clean build outputs and regenerate code

HELP_WIDTH := $(shell grep -h '^[a-z][^ ]*:.*\#\#' $(MAKEFILE_LIST) 2>/dev/null | \
	cut -d':' -f1 | awk '{printf "%d\n", length}' | sort -rn | head -1)

help:  ## Show this help
	@printf "\nSpecify a command. The choices are:\n\n"
	@grep -Eh '^[0-9a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[0;36m%-$(HELP_WIDTH)s  \033[m %s\n", $$1, $$2}' | \
		sort
	@echo ""

clean:  ## Remove build outputs from bin/
	rm -rf ${PWD}/bin/*

#########################
## Code generation
#########################

gen: rs-gen-proto api-gen-proto ee/psso/gen  ## Generate protobuf bindings and PSSO sources

rs-gen-proto:  ## Generate Rust protobuf bindings into ak-platform
	cargo install protoc-gen-prost
	cargo install protoc-gen-tonic
	cargo install protoc-gen-prost-crate
	cargo install protoc-gen-prost-serde
	mkdir -p $(PROTO_OUT)
	protoc \
		--prost_out=$(PROTO_OUT) \
		--prost_opt=compile_well_known_types \
		--prost_opt=extern_path=.google.protobuf=::pbjson_types \
		--prost-crate_out=$(PROTO_OUT) \
		--prost-crate_opt=no_features \
		--tonic_out=$(PROTO_OUT) \
		--prost-serde_out=$(PROTO_OUT) \
		-I $(PROTO_DIR) \
		${PROTO_DIR}/*
# protoc-gen-prost-serde emits `&FIELDS`; clippy --fix no longer rewrites it since the generated
# module allows all lints
	$(SED_INPLACE) 's/{:?}", &FIELDS)/{:?}", FIELDS)/g' $(PROTO_OUT)/*/*.serde.rs
	"$(MAKE)" lint-fix-rust

api-gen-proto:  ## Generate Go and Python bindings for the public agent API
	go install google.golang.org/protobuf/cmd/protoc-gen-go@v1.36.12
	go install google.golang.org/grpc/cmd/protoc-gen-go-grpc@v1.6.2
	protoc \
		--go_out=${PWD}/api/go \
		--go_opt=module=$(API_GO_MODULE) \
		--go-grpc_out=${PWD}/api/go \
		--go-grpc_opt=module=$(API_GO_MODULE) \
		$(foreach p,$(API_PROTOS),--go_opt=M$(p)=$(API_GO_MODULE)/$(basename $(p)) --go-grpc_opt=M$(p)=$(API_GO_MODULE)/$(basename $(p))) \
		-I $(PROTO_DIR) \
		$(API_PROTOS)
	cd ${PWD}/api/go && go mod tidy
	uvx --from grpcio-tools==1.85.1 --with grpclib==0.4.9 python -m grpc_tools.protoc \
		--python_out=$(API_PY_PKG) \
		--pyi_out=$(API_PY_PKG) \
		--grpclib_python_out=$(API_PY_PKG) \
		-I $(PROTO_DIR) \
		$(API_PROTOS)
	# protoc emits top-level imports; make them package-relative.
	$(SED_INPLACE) -E 's/^import ([a-z_]+_pb2)/from . import \1/' $(API_PY_PKG)/*_pb2.py $(API_PY_PKG)/*_pb2.pyi $(API_PY_PKG)/*_grpc.py

api-test:  ## Run the public agent API binding tests
	cd ${PWD}/api/python && uv run --locked pytest -q tests
	cd ${PWD}/api/go && go test ./...

#########################
## Lint
#########################

# credprovider and browser-host are Windows-only workspace members: the first
# is written against Win32 APIs that don't exist off Windows, the second
# renders through WebView2. e2e drives both. They stay workspace members so one
# lockfile and one cargo invocation cover the repo, but clippy can only build
# them on Windows -- `make ee/wcp/lint` covers them there.
ifeq ($(OS),Windows_NT)
# nss and pam are unix-only, the touchid prompt is macOS-only, the polkit agent and the GTK app
# are Linux-only.
RS_LINT_EXCLUDE := --exclude ak-nss --exclude ak-pam --exclude ak-platform-authz-macos --exclude ak-platform-authz-polkit --exclude ak-agent-desktop-gtk
else
RS_LINT_EXCLUDE := --exclude ak-ee-wcp --exclude ak-ee-wcp-browser-host --exclude ak-ee-wcp-e2e
# pam-bindings only compiles against Linux-PAM, the polkit agent against polkit, the GTK app
# against GTK 4.
ifneq ($(PLATFORM),gnu/linux)
RS_LINT_EXCLUDE += --exclude ak-pam --exclude ak-platform-authz-polkit --exclude ak-agent-desktop-gtk
endif
# The touchid prompt is a Swift library, built with the macOS SDK.
ifneq ($(PLATFORM),darwin)
RS_LINT_EXCLUDE += --exclude ak-platform-authz-macos
endif
endif

lint-fix-rust:  ## Format Rust sources (rustfmt) and apply clippy fixes
	$(CARGO) +nightly fmt --all -- --config-path "${PWD}/.cargo/rustfmt.toml"
	$(CARGO) clippy --fix --allow-dirty --workspace $(RS_LINT_EXCLUDE)

lint-fix: lint-fix-rust  ## Format and automatically fix Rust sources

lint-spellcheck:  ## Reports spelling errors
	pnpm install
	pnpm run lint:spellcheck

lint-shellcheck:  ## Lint all shell scripts
	git ls-files -z '*.sh' 'vpkg/macos/scripts/*install' | xargs -0 shellcheck --format=gcc

lint: lint-shellcheck browser-ext/lint ak-cli/ui/lint ci-lint-rustfmt ci-lint-clippy ci-lint-cargo-deny  ## Lint shell scripts, JS and the Rust workspace

#########################
## Test
#########################

test-integration:  ## Run integration tests
	"$(MAKE)" test GO_TEST_FLAGS=-tags=integration

test-e2e: containers/e2e/local-build  ## Build the e2e container and run the e2e tests
	rm -rf ak-platform-e2e/coverage/rs
	$(call cargo_test,ak-platform-e2e)

# CI runs the packaging tests (tests/pkg.rs) in their own per-arch job: they
# need neither authentik nor the e2e test machine.
test-e2e-ci:
	$(call cargo_test,ak-platform-e2e,-E 'not binary(pkg)')

test-e2e-pkg-ci:
	cargo nextest run -p ak-platform-e2e -E 'binary(pkg)' --no-fail-fast

test-e2e-convert:  ## Convert the coverage of the e2e test machines to lcov
	hack/e2e_coverage.py ak-platform-e2e/coverage/rs cache/rs-e2e-coverage.lcov \
		bin/cli/ak bin/agent/ak-agent bin/sysd/ak-sysd \
		bin/nss/libnss_authentik.so bin/pam/libpam_authentik.so

test-setup:  ## Configure ak-cli against the local authentik instance
	cargo run -p ak-cli -- -v config setup --authentik-url http://authentik:9000

test-ssh:  ## SSH into the test machine
	ssh akadmin@localhost

test-shell:  ## Open a shell in the test machine container
	docker exec -it authentik-platform_devcontainer-test-machine-1 bash

test-join:  ## Join the test machine to the local authentik domain
	docker exec \
		-it \
		--env AK_SYS_INSECURE_ENV_TOKEN=test-enroll-key \
		authentik-platform_devcontainer-test-machine-1 \
		ak-sysd domains join ak -a http://authentik:9000

test-full: clean ak-platform-authz-polkit/build ak-agent/test-deploy ak-sysd/test-deploy ak-cli/test-deploy ak-nss/test-deploy ak-pam/test-deploy test-ssh  ## Deploy all components to the test machine and SSH into it

dev--initialize: containers/test/local-build

#########################
## Release
#########################

bump:  ## Bump the platform version. Usage: make bump version=x.y.z
ifndef version
	$(error Usage: make bump version=x.y.z )
endif
	$(SED_INPLACE) 's/VERSION = .*/VERSION = ${version}/g' common.mk
	$(SED_INPLACE) 's/^version = "${VERSION}"/version = "${version}"/g' ${TOP}/Cargo.toml ${TOP}/Cargo.lock
	$(SED_INPLACE) 's/Settings Schema (${VERSION})/Settings Schema (${version})/' ${TOP}/ak-agent/settings.schema.json
	"$(MAKE)" browser-ext/bump
	"$(MAKE)" vpkg/macos/bump
	"$(MAKE)" ee/psso/bump || true

print-version:  ## Print the current version
	@echo ${VERSION}

# Must match the release the apps report (`ak_meta::sentry_options`, browser-ext `sentry.ts`).
SENTRY_RELEASE := ak-platform@${VERSION}
SENTRY_RELEASES_CLI := npx @sentry/cli releases --org authentik-security-inc --project platform

# Associates commits with the release so `Fixes PLATFORM-123` resolves issues on release.
sentry-release:  ## Create and finalize the Sentry release for this version
	${SENTRY_RELEASES_CLI} new ${SENTRY_RELEASE}
	${SENTRY_RELEASES_CLI} set-commits --auto --ignore-missing ${SENTRY_RELEASE}
	${SENTRY_RELEASES_CLI} finalize ${SENTRY_RELEASE}

#########################
## CI
#########################
# These targets are used by GitHub actions to allow usage of matrix
# which makes the YAML File a lot smaller

ci--meta-debug:
	$(CARGO) --version || echo "No rust installed"
	$(CARGO) +nightly fmt --version || echo "No nightly rustfmt installed"

ci-install-deps:
ifeq ($(PLATFORM),gnu/linux)
ifeq ($(CI),true)
	sudo apt-get update
	sudo apt-get install -y \
		build-essential pkg-config libpam0g-dev libudev-dev libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf \
		libdbus-1-dev libtss2-dev libgtk-4-dev libadwaita-1-dev libpolkit-agent-1-dev
endif
endif

ci-lint-rustfmt: ci--meta-debug
	$(CARGO) +nightly fmt --all --check -- --config-path "${PWD}/.cargo/rustfmt.toml"

ci-lint-clippy: ci--meta-debug
	$(CARGO) clippy --workspace --keep-going $(RS_LINT_EXCLUDE) -- -D warnings

ci-lint-cargo-deny: ci--meta-debug
	$(CARGO) deny --config "${PWD}/.cargo/deny.toml" --locked --workspace check

# Same platform filters as clippy; ak-platform-e2e needs a live authentik (test-e2e-ci).
RS_TEST_EXCLUDE := $(RS_LINT_EXCLUDE) --exclude ak-platform-e2e
RS_TEST_ARGS := --no-tests pass --no-fail-fast
ifeq ($(OS),Windows_NT)
WCP_TEST_PACKAGES := -p ak-ee-wcp-wire -p ak-ee-wcp -p ak-ee-wcp-browser-host -p ak-ee-wcp-e2e
# The wcp e2e tests load the real DLL/exe, so they get their own pass: built
# first, and not rebuilt with workspace-wide feature unification.
# osquery links the static CRT, so facts and sysd get their own crt-static pass;
# ee/wcp ships without it.
RS_TEST_EXCLUDE += --exclude ak-ee-wcp-wire --exclude ak-ee-wcp --exclude ak-ee-wcp-browser-host --exclude ak-ee-wcp-e2e \
	--exclude ak-platform-facts --exclude ak-sysd
RS_TEST_POST := cargo build -p ak-ee-wcp -p ak-ee-wcp-browser-host && \
	cargo nextest run $(WCP_TEST_PACKAGES) $(RS_TEST_ARGS) && \
	RUSTFLAGS="$$RUSTFLAGS -C target-feature=+crt-static" \
	cargo nextest run -p ak-platform-facts -p ak-sysd $(RS_TEST_ARGS) &&
endif

# One chained command: .ONESHELL is a no-op on the GnuWin32 make (see ee/wcp/Makefile).
ci-test-rust: ci--meta-debug
	mkdir -p "${TOP}cache"
	cd "${TOP}" && \
		export AK_WCP_E2E=1 && \
		eval "$$(cargo llvm-cov show-env --export-prefix)" && \
		cargo llvm-cov clean --workspace && \
		cargo nextest run --workspace $(RS_TEST_EXCLUDE) $(RS_TEST_ARGS) && \
		$(RS_TEST_POST) \
		cargo llvm-cov report --codecov --ignore-filename-regex generated \
			--output-path "${TOP}cache/llvm-cov-target.json"

#########################
## Subprojects
#########################

ak-pam/%:
	"$(MAKE)" -C "${TOP}/ak-pam" $*

ak-nss/%:
	"$(MAKE)" -C "${TOP}/ak-nss" $*

ak-browser-support/%:
	"$(MAKE)" -C "${TOP}/ak-browser-support" $*

ak-cli/%:
	"$(MAKE)" -C "${TOP}/ak-cli" $*

ak-platform/%:
	"$(MAKE)" -C "${TOP}/ak-platform" $*

ak-sysd/%:
	"$(MAKE)" -C "${TOP}/ak-sysd" $*

ak-platform-authz-polkit/%:
	"$(MAKE)" -C "${TOP}/ak-platform-authz-polkit" $*

ak-agent/%:
	"$(MAKE)" -C "${TOP}/ak-agent" $*

ak-agent-desktop/%:
	"$(MAKE)" -C "${TOP}/ak-agent-desktop" $*

ak-agent-desktop-gtk/%:
	"$(MAKE)" -C "${TOP}/ak-agent-desktop-gtk" $*

ak-agent-desktop-macos/%:
	"$(MAKE)" -C "${TOP}/ak-agent-desktop-macos" $*

ak-agent-desktop-winui/%:
	"$(MAKE)" -C "${TOP}/ak-agent-desktop-winui" $*

ak-api-cli-gen/%:
	"$(MAKE)" -C "${TOP}/ak-api-cli-gen" $*

ak-platform-facts/%:
	"$(MAKE)" -C "${TOP}/ak-platform-facts" $*

ak-platform-keyring/%:
	"$(MAKE)" -C "${TOP}/ak-platform-keyring" $*

ak-platform-serde-policy/%:
	"$(MAKE)" -C "${TOP}/ak-platform-serde-policy" $*

ak-platform-authz/%:
	"$(MAKE)" -C "${TOP}/ak-platform-authz" $*

ak-platform-authz-caller/%:
	"$(MAKE)" -C "${TOP}/ak-platform-authz-caller" $*

ak-api-cli/%:
	"$(MAKE)" -C "${TOP}/ak-api-cli" $*

ak-flow-executor/%:
	"$(MAKE)" -C "${TOP}/ak-flow-executor" $*

ak-meta/%:
	"$(MAKE)" -C "${TOP}/ak-meta" $*

ak-meta-macros/%:
	"$(MAKE)" -C "${TOP}/ak-meta-macros" $*

browser-ext/%:
	"$(MAKE)" -C "${TOP}/browser-ext/" $*

ak-cli/ui/%:
	"$(MAKE)" -C "${TOP}/ak-cli/ui/" $*

ee/psso/%:
	"$(MAKE)" -C "${TOP}/ee/psso/" $*

ee/wcp/%:
	"$(MAKE)" -C "${TOP}/ee/wcp/" $*

vpkg/macos/%:
	"$(MAKE)" -C "${TOP}/vpkg/macos" $*

vpkg/windows/%:
	"$(MAKE)" -C "${TOP}/vpkg/windows" $*

vpkg/linux/%:
	"$(MAKE)" -C "${TOP}/vpkg/linux" $*

containers/builder/%:
	"$(MAKE)" -C "${TOP}/containers/builder" $*

containers/selenium/%:
	"$(MAKE)" -C "${TOP}/containers/selenium" $*

containers/test/%:
	"$(MAKE)" -C "${TOP}/containers/test" $*

containers/e2e/%:
	"$(MAKE)" -C "${TOP}/containers/e2e" $*

containers/ssh/%:
	"$(MAKE)" -C "${TOP}/containers/ssh" $*
