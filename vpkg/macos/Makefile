include ../../common.mk

TARGET := vpkg/macos
MACOS_APP_NAME := authentik Agent.app
MACOS_SIGN_CERT ?= 33B1F66E06FD7D8088F2301D240AE13F00399685
# "Developer ID Installer" identity for the pkg; unset skips pkg signing
MACOS_INSTALLER_CERT ?=
# Notarization (App Store Connect API key); unset skips notarization
MACOS_NOTARY_KEY_PATH ?=
MACOS_NOTARY_KEY_ID ?=
MACOS_NOTARY_ISSUER ?=

.PHONY: lint
lint:
	$(call lint_shellcheck,"${PWD}/scripts")

.PHONY: bump
bump:
	"${TOP}/hack/plist.py" "${PWD}/${MACOS_APP_NAME}/Contents/Info.plist" "CFBundleVersion" "${VERSION}"
	"${TOP}/hack/plist.py" "${PWD}/${MACOS_APP_NAME}/Contents/Info.plist" "CFBundleShortVersionString" "${VERSION}"

.PHONY: local
local:
	$(MAKE) -C "${TOP}" RUST_BUILD_FLAGS="-C debug-assertions" -j \
		ak-agent-desktop/build \
		ak-sysd/build \
		ak-sysd-ctrl-relay/build \
		ee/psso/build \
		ak-browser-support/build \
		ak-cli/build
	$(MAKE) -C "${TOP}" DEV_BUILD=1 vpkg/macos/build-app

.PHONY: build-app
build-app:
	mkdir -p "${TOP}/bin/${TARGET}"
	mkdir -p "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS"
	mkdir -p "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/PlugIns"
	mkdir -p "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/Resources"
	mkdir -p "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/Library/LaunchDaemons"
	chmod +x "${TOP}/bin/cli/ak"
	chmod +x "${TOP}/bin/sysd/ak-sysd"
	chmod +x "${TOP}/bin/sysd-ctrl-relay/ak-sysd-ctrl-relay"
	chmod +x "${TOP}/bin/agent-desktop/ak-agent-desktop"
	chmod +x "${TOP}/bin/browser_support/ak-browser-support"
	"${TOP}/hack/completions.sh" \
		"${TOP}/bin/sysd/ak-sysd" \
		"${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/Resources/" \
		"sysd"
	"${TOP}/hack/completions.sh" \
		"${TOP}/bin/cli/ak" \
		"${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/Resources/" \
		"ak"
	cp -R "${PWD}/${MACOS_APP_NAME}" "${TOP}/bin/${TARGET}/"
ifeq (${DEV_BUILD}, 1)
	"${TOP}/hack/plist.py" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/Info.plist" "CFBundleIdentifier" "io.goauthentik.platform.dev.agent"
endif
# Ad-hoc signing (MACOS_SIGN_CERT=-) is used for CI builds without signing secrets (external PRs)
ifneq (${MACOS_SIGN_CERT}, -)
	cp "$(shell grep -Rl io.goauthentik.platform.agent ~/Library/Developer/Xcode/UserData/Provisioning\ Profiles)" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/embedded.provisionprofile"
endif
	cp "${TOP}/bin/agent-desktop/ak-agent-desktop" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS/"
	cp "${TOP}/bin/cli/ak" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS/"
	cp "${TOP}/bin/sysd/ak-sysd" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS/"
	cp "${TOP}/bin/sysd-ctrl-relay/ak-sysd-ctrl-relay" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS/"
	cp "${PWD}/scripts/sysd-ctrl-relay-daemon.plist" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/Library/LaunchDaemons/io.goauthentik.platform.sysd-ctrl-relay.plist"
	cp "${TOP}/bin/browser_support/ak-browser-support" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS/ak-browser-support"
	cp -R "${TOP}/bin/psso/PSSO.appex" "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/PlugIns/PSSO.appex"
	chmod +x "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/PlugIns/PSSO.appex/Contents/MacOS/"*
# Notarization requires every Mach-O to be signed with hardened runtime and a timestamp
	for bin in ak ak-sysd ak-browser-support; do \
		codesign \
			--force \
			--options runtime \
			--timestamp \
			--sign ${MACOS_SIGN_CERT} \
			"${TOP}/bin/${TARGET}/${MACOS_APP_NAME}/Contents/MacOS/$${bin}"; \
	done
	codesign \
		--force \
		--verify \
		--verbose \
		--options runtime \
		--timestamp \
		--entitlements "${PWD}/authentikEndpoint.entitlements" \
		--sign ${MACOS_SIGN_CERT} \
		"${TOP}/bin/${TARGET}/${MACOS_APP_NAME}"

.PHONY: package
package: build-app
# Non-relocatable, otherwise Installer installs over any app with the same bundle ID (e.g. a local build)
	rm -rf "${TOP}/bin/${TARGET}/root"
	mkdir -p "${TOP}/bin/${TARGET}/root"
	mv "${TOP}/bin/${TARGET}/${MACOS_APP_NAME}" "${TOP}/bin/${TARGET}/root/"
	pkgbuild --analyze --root "${TOP}/bin/${TARGET}/root" "${TOP}/bin/${TARGET}/component.plist"
	plutil -replace 0.BundleIsRelocatable -bool NO "${TOP}/bin/${TARGET}/component.plist"
	pkgbuild \
		--root "${TOP}/bin/${TARGET}/root" \
		--component-plist "${TOP}/bin/${TARGET}/component.plist" \
		--identifier "io.goauthentik.agent" \
		--version "${VERSION}" \
		--scripts "${PWD}/scripts" \
		--install-location /Applications \
		"${TOP}/bin/${TARGET}/agent.pkg"
	productbuild \
		$(if ${MACOS_INSTALLER_CERT},--sign "${MACOS_INSTALLER_CERT}" --timestamp) \
		--distribution "${PWD}/distribution.xml" \
		--package-path "${TOP}/bin/${TARGET}" \
		--resources "${PWD}/resources" \
		"${TOP}/bin/${TARGET}/authentik Agent Installer.pkg"
	cd "${TOP}/bin/${TARGET}" && rm -rf "agent.pkg" "component.plist" "root"
ifneq (${MACOS_NOTARY_KEY_PATH},)
	result=$$(xcrun notarytool submit \
		--key "${MACOS_NOTARY_KEY_PATH}" \
		--key-id "${MACOS_NOTARY_KEY_ID}" \
		--issuer "${MACOS_NOTARY_ISSUER}" \
		--wait \
		--output-format json \
		"${TOP}/bin/${TARGET}/authentik Agent Installer.pkg") && \
	echo "$${result}" && \
	if [ "$$(echo "$${result}" | plutil -extract status raw -o - -)" != "Accepted" ]; then \
		xcrun notarytool log \
			--key "${MACOS_NOTARY_KEY_PATH}" \
			--key-id "${MACOS_NOTARY_KEY_ID}" \
			--issuer "${MACOS_NOTARY_ISSUER}" \
			"$$(echo "$${result}" | plutil -extract id raw -o - -)"; \
		exit 1; \
	fi
	xcrun stapler staple "${TOP}/bin/${TARGET}/authentik Agent Installer.pkg"
endif
