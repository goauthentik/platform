include ../common.mk

TARGET := agent-desktop-macos
CRATE := ak-agent-desktop-macos
LIB := libak_agent_desktop_macos.a
# Same name as the Tauri app this replaces: the bundle, installer and ak-sysd know it by that.
BIN := ak-agent-desktop
APP_DIR := ${PWD}/app
GENERATED := ${APP_DIR}/Generated
SWIFT_SOURCES := "${APP_DIR}/Package.swift" "${APP_DIR}/Sources"
# Swift Build, the default since Xcode 27, links without the SDK's version. macOS then takes the app
# for one built with the macOS 15 SDK, and draws it in that release's style.
SWIFT_BUILD := swift build --build-system native --package-path "${APP_DIR}" --scratch-path "${TOP}cache/${TARGET}"
DEV_APP := ${TOP}bin/${TARGET}/authentik Agent Dev.app
SKELETON := ${TOP}vpkg/macos/authentik Agent.app

.PHONY: clean
clean:
	cd "${TOP}" && rm -rf "bin/${TARGET}" "cache/${TARGET}"
	rm -rf "${GENERATED}"

# $(1): directory of the static library, relative to the repo; $(2): directory for the bindings
# tool, $(3): its cargo flags.
define generate_bindings
	mkdir -p "${GENERATED}/tmp" "${GENERATED}/AgentCore" "${GENERATED}/AgentCoreFFI"
	cargo run --target-dir "${TOP}$(2)" $(3) -p $(CRATE) --features bindgen --bin $(CRATE)-bindgen -- \
		generate "${TOP}$(1)/$(LIB)" --language swift --no-format --out-dir "${GENERATED}/tmp"
	mv "${GENERATED}/tmp/AgentCore.swift" "${GENERATED}/AgentCore/"
	mv "${GENERATED}/tmp/module.h" "${GENERATED}/tmp/module.modulemap" "${GENERATED}/AgentCoreFFI/"
	rm -rf "${GENERATED}/tmp"
endef

.PHONY: build
build:
	mkdir -p "${TOP}/bin/${TARGET}" "${TOP}/cache/shared"
	$(call cargo_build_local,$(TARGET),--lib -p $(CRATE))
	$(call generate_bindings,cache/shared/release,cache/_local,)
# SwiftPM doesn't relink when only the static library changed.
	rm -f "${TOP}cache/${TARGET}/release/${BIN}"
	AGENT_CORE_LIB_DIR="${TOP}cache/shared/release" ${SWIFT_BUILD} -c release
	cp "${TOP}cache/${TARGET}/release/${BIN}" "${TOP}/bin/${TARGET}/${BIN}"
	rm -rf "${TOP}cache/${TARGET}/symbols"
	mkdir -p "${TOP}cache/${TARGET}/symbols"
	dsymutil "${TOP}/bin/${TARGET}/${BIN}" -o "${TOP}cache/${TARGET}/symbols/${BIN}.dSYM"
	strip -S -x "${TOP}/bin/${TARGET}/${BIN}"
ifdef SENTRY_AUTH_TOKEN
	@$(call sentry_upload_symbols,"${TOP}cache/${TARGET}/symbols")
endif

# A bundle of its own, since notifications only work from one. It doesn't take the deep links of an
# installed authentik Agent.
.PHONY: build-dev
build-dev:
	cargo build --lib -p $(CRATE)
	$(call generate_bindings,cache/_local/debug,cache/_local,)
	rm -f "${TOP}cache/${TARGET}/debug/${BIN}"
	AGENT_CORE_LIB_DIR="${TOP}cache/_local/debug" ${SWIFT_BUILD}
	rm -rf "${DEV_APP}"
	mkdir -p "${DEV_APP}/Contents/MacOS" "${DEV_APP}/Contents/Resources"
	cp "${SKELETON}/Contents/Info.plist" "${DEV_APP}/Contents/"
	cp "${SKELETON}/Contents/Resources/icon.icns" "${DEV_APP}/Contents/Resources/"
	plutil -replace CFBundleIdentifier -string "io.goauthentik.platform.dev.agent" "${DEV_APP}/Contents/Info.plist"
	plutil -remove CFBundleURLTypes "${DEV_APP}/Contents/Info.plist"
	cp "${TOP}cache/${TARGET}/debug/${BIN}" "${DEV_APP}/Contents/MacOS/"
	codesign --force --sign - "${DEV_APP}"

.PHONY: dev
dev: build-dev
	"${DEV_APP}/Contents/MacOS/${BIN}"

.PHONY: test
test:
	$(call cargo_test,$(CRATE))

.PHONY: lint
lint:
	swift format lint \
		--strict \
		--configuration "${TOP}/.github/swift-format.json" \
		--recursive \
		--parallel \
		$(SWIFT_SOURCES)

.PHONY: lint-fix
lint-fix:
	swift format format \
		-i \
		--parallel \
		--configuration "${TOP}/.github/swift-format.json" \
		--recursive \
		$(SWIFT_SOURCES)
