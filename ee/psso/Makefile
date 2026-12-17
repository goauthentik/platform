include ../../common.mk

TARGET := psso
XCB_DEF_ARGS = -scheme PSSO \
		-project authentikPlatform.xcodeproj \
		-derivedDataPath "${TOP}/cache/${TARGET}"
XCB_EXTRA_ARGS =
SOURCES := "${PWD}/App" \
		"${PWD}/Bridge" \
		"${PWD}/PSSO"

.PHONY: clean
clean:
	xcodebuild ${XCB_DEF_ARGS} clean
	cd ${TOP} && rm -rf bin/${TARGET}

.PHONY: bump
bump:
	$(SED_INPLACE) 's/^MARKETING_VERSION = .*/MARKETING_VERSION = ${VERSION}/;s/^CURRENT_PROJECT_VERSION = .*/CURRENT_PROJECT_VERSION = ${VERSION}/' "${PWD}/Version.xcconfig"

.PHONY: build
build: sysd-core
	mkdir -p ${TOP}/bin/${TARGET}
	mkdir -p ${TOP}/cache/${TARGET}
	xcodebuild \
		${XCB_DEF_ARGS} \
		-configuration Release \
		-showBuildSettings \
		${XCB_EXTRA_ARGS}
	set -o pipefail && xcodebuild \
		${XCB_DEF_ARGS} \
		-configuration Release \
		CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO \
		OTHER_CODE_SIGN_FLAGS=--timestamp \
		${XCB_EXTRA_ARGS} | xcbeautify
	cp -R "${TOP}/cache/${TARGET}/Build/Products/Release/PSSO.appex" "${TOP}/bin/${TARGET}/PSSO.appex"
# tar keeps the framework symlinks and permissions, which CI artifacts drop and which break the signature
	tar -cf "${TOP}/bin/${TARGET}.tar" -C "${TOP}/bin" "${TARGET}"
ifdef SENTRY_AUTH_TOKEN
	@$(call sentry_upload_symbols,"${TOP}/bin/${TARGET}")
endif

# Builds the iOS container app and its SSO extension, unsigned, to catch build breaks; the
# device and TestFlight builds are signed in Xcode for now.
.PHONY: build-ios
build-ios: sysd-core
	mkdir -p ${TOP}/cache/${TARGET}
	set -o pipefail && xcodebuild \
		-scheme App \
		-project authentikPlatform.xcodeproj \
		-derivedDataPath "${TOP}/cache/${TARGET}" \
		-configuration Release \
		-destination 'generic/platform=iOS' \
		CODE_SIGNING_ALLOWED=NO \
		build | xcbeautify

.PHONY: test
test: sysd-core
	rm -rf "${TOP}/cache/${TARGET}/test.xcresult"
	xcodebuild \
		${XCB_DEF_ARGS} \
		test \
		-testPlan TestUnit \
		-resultBundlePath "${TOP}/cache/${TARGET}/test.xcresult" \
		-enableCodeCoverage YES \
		${XCB_EXTRA_ARGS}
	xcresultparser \
		--output-format cobertura \
		-e "${PWD}/Bridge/Generated" \
		"${TOP}/cache/${TARGET}/test.xcresult" > "${TOP}/cache/${TARGET}/coverage.xml"
	xcresultparser \
		--output-format junit \
		-e "${PWD}/Bridge/Generated" \
		"${TOP}/cache/${TARGET}/test.xcresult" > "${TOP}/cache/${TARGET}/junit.xml"

.PHONY: lint
lint:
	swift format lint \
		--configuration "${TOP}/.github/swift-format.json" \
		--recursive \
		--parallel \
		$(SOURCES)

.PHONY: lint-fix
lint-fix:
	swift format format \
		-i \
		--parallel \
		--configuration "${TOP}/.github/swift-format.json" \
		--recursive \
		$(SOURCES)

.PHONY: gen
gen:
	protoc \
		--grpc-swift-2_out=${PWD}/Bridge/Generated \
		--grpc-swift-2_opt=Server=False \
		--grpc-swift-2_opt=UseAccessLevelOnImports=True \
		--swift_out=${PWD}/Bridge/Generated \
		--swift_opt=ImplementationOnlyImports=true \
		-I $(PROTO_DIR) \
		$(PROTO_DIR)/**
	$(SED_INPLACE) 's/@_implementationOnly import/internal import/g' ${PWD}/Bridge/Generated/*

SYSD_CORE_CRATE := ak-sysd-core
SYSD_CORE_LIB := libak_sysd_core
SYSD_CORE_GEN := ${PWD}/SysdCore
CARGO_TARGET := ${TOP}/cache/_local

# Builds ak-sysd-core for the iOS SSO extension and its container app: a static
# xcframework plus the uniffi Swift bindings, both under SysdCore/ (not checked in).
.PHONY: sysd-core
sysd-core:
	rustup target add aarch64-apple-ios aarch64-apple-ios-sim
	cargo rustc -p $(SYSD_CORE_CRATE) --lib --crate-type staticlib --release --target aarch64-apple-ios
	cargo rustc -p $(SYSD_CORE_CRATE) --lib --crate-type staticlib --release --target aarch64-apple-ios-sim
	# ponytail: arm64-only macOS slice (the container app links it); add x86_64 via lipo if needed.
	cargo rustc -p $(SYSD_CORE_CRATE) --lib --crate-type staticlib --release --target aarch64-apple-darwin
	cargo rustc -p $(SYSD_CORE_CRATE) --lib --crate-type cdylib
	rm -rf $(SYSD_CORE_GEN) && mkdir -p $(SYSD_CORE_GEN)/Swift $(SYSD_CORE_GEN)/headers
	cargo run -p $(SYSD_CORE_CRATE) --features bindgen --bin uniffi-bindgen -- generate \
		--library $(CARGO_TARGET)/debug/$(SYSD_CORE_LIB).dylib --language swift --out-dir $(SYSD_CORE_GEN)/tmp
	mv $(SYSD_CORE_GEN)/tmp/*.swift $(SYSD_CORE_GEN)/Swift/
	mv $(SYSD_CORE_GEN)/tmp/*.h $(SYSD_CORE_GEN)/headers/
	mv $(SYSD_CORE_GEN)/tmp/*.modulemap $(SYSD_CORE_GEN)/headers/module.modulemap
	rm -rf $(SYSD_CORE_GEN)/tmp
	xcodebuild -create-xcframework \
		-library $(CARGO_TARGET)/aarch64-apple-ios/release/$(SYSD_CORE_LIB).a -headers $(SYSD_CORE_GEN)/headers \
		-library $(CARGO_TARGET)/aarch64-apple-ios-sim/release/$(SYSD_CORE_LIB).a -headers $(SYSD_CORE_GEN)/headers \
		-library $(CARGO_TARGET)/aarch64-apple-darwin/release/$(SYSD_CORE_LIB).a -headers $(SYSD_CORE_GEN)/headers \
		-output $(SYSD_CORE_GEN)/AkSysdCore.xcframework
