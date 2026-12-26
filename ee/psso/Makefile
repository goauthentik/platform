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
	"${TOP}/hack/plist.py" "${PWD}/PSSO/Info.plist" "CFBundleVersion" "${VERSION}"
	"${TOP}/hack/plist.py" "${PWD}/PSSO/Info.plist" "CFBundleShortVersionString" "${VERSION}"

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
# ponytail: arm64-only macOS slice (the container app links it); add x86_64 via lipo if needed.
SYSD_CORE_MACOS_TARGET := aarch64-apple-darwin
# CI only builds for macOS and sets this to empty to skip the iOS slices.
SYSD_CORE_IOS_TARGETS ?= aarch64-apple-ios aarch64-apple-ios-sim
SYSD_CORE_TARGETS := $(SYSD_CORE_IOS_TARGETS) $(SYSD_CORE_MACOS_TARGET)

# Builds ak-sysd-core for the iOS SSO extension and its container app: a static
# xcframework plus the uniffi Swift bindings, both under SysdCore/ (not checked in).
# The bindings are generated from the macOS slice, with the same profile and target,
# so the dependencies are only built once per slice.
.PHONY: sysd-core
sysd-core:
	rustup target add $(SYSD_CORE_TARGETS)
	set -e; for target in $(SYSD_CORE_TARGETS); do \
		cargo rustc -p $(SYSD_CORE_CRATE) --lib --crate-type staticlib --release --target $$target; \
	done
	rm -rf $(SYSD_CORE_GEN) && mkdir -p $(SYSD_CORE_GEN)/Swift $(SYSD_CORE_GEN)/headers
	cargo run -p $(SYSD_CORE_CRATE) --release --target $(SYSD_CORE_MACOS_TARGET) \
		--features bindgen --bin uniffi-bindgen -- generate \
		--library $(CARGO_TARGET)/$(SYSD_CORE_MACOS_TARGET)/release/$(SYSD_CORE_LIB).a \
		--language swift --out-dir $(SYSD_CORE_GEN)/tmp
	mv $(SYSD_CORE_GEN)/tmp/*.swift $(SYSD_CORE_GEN)/Swift/
	mv $(SYSD_CORE_GEN)/tmp/*.h $(SYSD_CORE_GEN)/headers/
	mv $(SYSD_CORE_GEN)/tmp/*.modulemap $(SYSD_CORE_GEN)/headers/module.modulemap
	rm -rf $(SYSD_CORE_GEN)/tmp
	xcodebuild -create-xcframework \
		$(foreach target,$(SYSD_CORE_TARGETS),-library $(CARGO_TARGET)/$(target)/release/$(SYSD_CORE_LIB).a -headers $(SYSD_CORE_GEN)/headers) \
		-output $(SYSD_CORE_GEN)/AkSysdCore.xcframework
