include ../../common.mk

CRATE := ak-mobile-core
LIB := libak_mobile_core
TARGET_DIR := ${TOP}/cache/_local
IOS_GEN := ${PWD}/ios/Generated

.PHONY: test
test:
	$(call cargo_test,$(CRATE))

SWIFT_SOURCES := ios/App ios/Shared ios/PushExtension

.PHONY: lint
lint: ios-lint android-lint

.PHONY: lint-fix
lint-fix: ios-lint-fix android-lint-fix

.PHONY: ios-lint
ios-lint:
	swift format lint --strict --configuration "${TOP}/.github/swift-format.json" --recursive --parallel $(SWIFT_SOURCES)

.PHONY: ios-lint-fix
ios-lint-fix:
	swift format format -i --configuration "${TOP}/.github/swift-format.json" --recursive --parallel $(SWIFT_SOURCES)

.PHONY: ios-core
ios-core:
	cargo rustc -p $(CRATE) --lib --crate-type staticlib --release --target aarch64-apple-ios
	cargo rustc -p $(CRATE) --lib --crate-type staticlib --release --target aarch64-apple-ios-sim
	cargo rustc -p $(CRATE) --lib --crate-type cdylib
	rm -rf $(IOS_GEN) && mkdir -p $(IOS_GEN)/Swift $(IOS_GEN)/headers
	cargo run -p $(CRATE) --features bindgen --bin uniffi-bindgen -- generate \
		--library $(TARGET_DIR)/debug/$(LIB).dylib --language swift --out-dir $(IOS_GEN)/tmp
	mv $(IOS_GEN)/tmp/*.swift $(IOS_GEN)/Swift/
	mv $(IOS_GEN)/tmp/*.h $(IOS_GEN)/headers/
	mv $(IOS_GEN)/tmp/*.modulemap $(IOS_GEN)/headers/module.modulemap
	rm -rf $(IOS_GEN)/tmp
	xcodebuild -create-xcframework \
		-library $(TARGET_DIR)/aarch64-apple-ios/release/$(LIB).a -headers $(IOS_GEN)/headers \
		-library $(TARGET_DIR)/aarch64-apple-ios-sim/release/$(LIB).a -headers $(IOS_GEN)/headers \
		-output $(IOS_GEN)/AkMobileCore.xcframework

.PHONY: ios-project
ios-project: ios-core
	cd ios && xcodegen

.PHONY: ios-build-sim
ios-build-sim: ios-project
	cd ios && xcodebuild -scheme authentik -project authentik.xcodeproj \
		-destination 'generic/platform=iOS Simulator' \
		-derivedDataPath "${TOP}/cache/mobile-ios" ARCHS=arm64 CODE_SIGNING_ALLOWED=NO build | xcbeautify

ANDROID_IMAGE := authentik/ak-mobile-android-builder
ANDROID_CACHE := ${TOP}/cache/android
RUST_VERSION := $(shell sed -n 's/channel = "\(.*\)"/\1/p' ${TOP}/rust-toolchain.toml)
GRADLE_VERSION := 9.9.3

# Android builds run in a container so the host needs only docker.
define android_docker
	mkdir -p $(ANDROID_CACHE)/cargo-registry
	docker run --rm --platform linux/amd64 \
		--volume "${TOP}:/workspace" \
		--volume "$(ANDROID_CACHE)/cargo-registry:/usr/local/cargo/registry" \
		--workdir /workspace/ee/mobile \
		--env CARGO_TARGET_DIR=/workspace/cache/android/target \
		--env GRADLE_USER_HOME=/workspace/cache/android/gradle \
		$(ANDROID_IMAGE) $(1)
endef

.PHONY: android-image
android-image:
	docker build --platform linux/amd64 --build-arg RUST_VERSION=$(RUST_VERSION) -t $(ANDROID_IMAGE) android

# One-off: (re)generate the checked-in gradle wrapper.
.PHONY: android-wrapper
android-wrapper:
	docker run --rm --volume "${PWD}/android:/p" --workdir /p \
		docker.io/library/gradle:$(GRADLE_VERSION)-jdk21 \
		gradle --no-daemon wrapper --gradle-version $(GRADLE_VERSION)

.PHONY: android-build
android-build: android-image
	$(call android_docker,make android-build-local)

.PHONY: android-lint
android-lint: android-image
	$(call android_docker,make android-lint-local)

.PHONY: android-lint-fix
android-lint-fix: android-image
	$(call android_docker,make android-lint-fix-local)

.PHONY: android-lint-local
android-lint-local:
	cd android && ./gradlew --no-daemon ktlintCheck

.PHONY: android-lint-fix-local
android-lint-fix-local:
	cd android && ./gradlew --no-daemon ktlintFormat

.PHONY: android-core-local
android-core-local:
	cargo ndk -t arm64-v8a -t x86_64 -o android/app/src/main/jniLibs \
		rustc -p $(CRATE) --lib --crate-type cdylib --release
	cargo rustc -p $(CRATE) --lib --crate-type cdylib
	rm -rf android/app/src/generated
	cargo run -p $(CRATE) --features bindgen --bin uniffi-bindgen -- generate \
		--library $${CARGO_TARGET_DIR}/debug/$(LIB).so --language kotlin \
		--out-dir android/app/src/generated/kotlin

.PHONY: android-build-local
android-build-local: android-core-local
	cd android && ./gradlew --no-daemon assembleDebug
