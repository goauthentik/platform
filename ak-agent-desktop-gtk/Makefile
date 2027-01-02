include ../common.mk

TARGET := agent-desktop-gtk
BIN := ak-agent-desktop-gtk

.PHONY: clean
clean:
	cd "${TOP}" && rm -rf "bin/${TARGET}"

.PHONY: dev
dev:
	cargo run -p ak-agent-desktop-gtk

build:
ifeq ($(CI),true)
	sudo apt-get update
	sudo apt-get install -y libgtk-4-dev libadwaita-1-dev libdbus-1-dev libtss2-dev
endif
	mkdir -p "${TOP}/bin/${TARGET}"
	mkdir -p "${TOP}/cache/shared"
	$(call cargo_build_local,$(TARGET),-p ak-agent-desktop-gtk)
	cp "${TOP}/cache/shared/release/${BIN}" "${TOP}/bin/${TARGET}/${BIN}"
ifdef SENTRY_AUTH_TOKEN
	@$(call sentry_upload_symbols,"${TOP}/cache/shared/release")
endif

.PHONY: test
test:
ifeq ($(CI),true)
	sudo apt-get update
	sudo apt-get install -y libgtk-4-dev libadwaita-1-dev libdbus-1-dev libtss2-dev
endif
	$(call cargo_test,ak-agent-desktop-gtk)
