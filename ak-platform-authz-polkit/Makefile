include ../common.mk

TARGET := platform-authz-polkit
BIN := ak-platform-authz-polkit

.PHONY: clean
clean:
	cd "${TOP}" && rm -rf "bin/${TARGET}"

build:
	mkdir -p "${TOP}/bin/${TARGET}"
	mkdir -p "${TOP}/cache/shared"
	$(call cargo_build,$(TARGET))
	cp "${TOP}/cache/shared/release/${BIN}" "${TOP}/bin/${TARGET}/${BIN}"
ifdef SENTRY_AUTH_TOKEN
	@$(call sentry_upload_symbols,"${TOP}/cache/shared/release")
endif

.PHONY: test
test:
	$(call cargo_test,ak-platform-authz-polkit)
