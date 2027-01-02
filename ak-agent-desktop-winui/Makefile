include ../common.mk

TARGET := agent-desktop-winui
BIN := ak-agent-desktop-winui.exe
RELEASE_DIR := ${TOP}/cache/shared/release
OUT_DIR := ${TOP}/bin/${TARGET}

.PHONY: clean
clean:
	cd "${TOP}" && rm -rf "bin/${TARGET}"

.PHONY: dev
dev:
	cargo run -p ak-agent-desktop-winui

# windows-reactor-setup stages the Windows App Runtime into cargo's output directory, next to
# everything else built there: DLLs and resource indexes, the XAML assets, and one directory of
# .mui files per language. They must keep their layout relative to the executable.
.PHONY: build
build:
	rm -rf "${OUT_DIR}"
	mkdir -p "${OUT_DIR}/runtime"
	mkdir -p "${TOP}/cache/shared"
	$(call cargo_build_local,$(TARGET),--features self-contained -p ak-agent-desktop-winui)
	cp "${RELEASE_DIR}/${BIN}" "${OUT_DIR}/"
	cd "${RELEASE_DIR}" && \
		find . -maxdepth 1 -type f \( -iname '*.dll' -o -iname '*.pri' \) ! -name 'ak_*' \
			-exec cp {} "${OUT_DIR}/runtime/" \; && \
		cp -r Microsoft.UI.Xaml "${OUT_DIR}/runtime/" && \
		find . -mindepth 2 -maxdepth 2 -type f -iname '*.mui' \
			-exec cp --parents {} "${OUT_DIR}/runtime/" \;
ifdef SENTRY_AUTH_TOKEN
	@$(call sentry_upload_symbols,"${RELEASE_DIR}")
endif

.PHONY: test
test:
	$(call cargo_test,ak-agent-desktop-winui)
