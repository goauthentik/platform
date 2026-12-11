include ../../common.mk

TARGET := vpkg/linux
DEB_BUILD_GNU_TYPE := $(shell dpkg-architecture -q DEB_BUILD_GNU_TYPE)
export DEB_BUILD_GNU_TYPE

# Built against the oldest supported EL policy. Newer policies load it as-is.
SELINUX_BUILDER_IMAGE ?= docker.io/library/almalinux:9

.PHONY: selinux
selinux:
	mkdir -p "${TOP}/bin/selinux"
	docker run --rm \
		--volume "$(CONTAINER_TOP):/workspace" \
		--workdir /tmp \
		$(SELINUX_BUILDER_IMAGE) \
		bash -euc ' \
			dnf install -q -y selinux-policy-devel; \
			cp /workspace/vpkg/linux/sysd/_rpm/selinux/authentik.* .; \
			cp /workspace/vpkg/linux/agent/_rpm/selinux/authentik_agent.* .; \
			make -f /usr/share/selinux/devel/Makefile authentik.pp authentik_agent.pp; \
			cp authentik.pp authentik_agent.pp /workspace/bin/selinux/'

.PHONY: package
package: selinux
	mkdir -p "${TOP}/bin/${TARGET}"
	mkdir -p "${TOP}/bin/cli/completions"
	mkdir -p "${TOP}/bin/sysd/completions"
	chmod +x "${TOP}/bin/cli/ak"
	chmod +x "${TOP}/bin/sysd/ak-sysd"
	chmod +x "${TOP}/bin/agent/ak-agent"
	chmod +x "${TOP}/bin/agent-desktop/ak-agent-desktop"
	chmod +x "${TOP}/bin/browser_support/ak-browser-support"
	"${TOP}/hack/completions.sh" \
		"${TOP}/bin/sysd/ak-sysd" \
		"${TOP}/bin/sysd/completions" \
		"sysd"
	"${TOP}/hack/completions.sh" \
		"${TOP}/bin/cli/ak" \
		"${TOP}/bin/cli/completions" \
		"ak"
	$(call nfpm_package,${TOP}/vpkg/linux/cli/nfpm.yaml,cli)
	$(call nfpm_package,${TOP}/vpkg/linux/sysd/nfpm.yaml,sysd)
	$(call nfpm_package,${TOP}/vpkg/linux/agent/nfpm.yaml,agent)
	$(call nfpm_package,${TOP}/vpkg/linux/nss/nfpm.yaml,nss)
	$(call nfpm_package,${TOP}/vpkg/linux/pam/nfpm.yaml,pam)
	$(call nfpm_package,${TOP}/vpkg/linux/agent-desktop/nfpm.yaml,agent-desktop)

.PHONY: lint
lint:
	$(call lint_shellcheck,"${PWD}/sysd")
	$(call lint_shellcheck,"${PWD}/agent")
	$(call lint_shellcheck,"${PWD}/agent-desktop")
	$(call lint_shellcheck,"${PWD}/nss")
	$(call lint_shellcheck,"${PWD}/pam")
