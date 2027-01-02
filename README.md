<p align="center">
    <img src="https://goauthentik.io/img/icon_top_brand_colour.svg" height="150" alt="authentik logo">
</p>

---

[![Code Coverage](https://img.shields.io/codecov/c/gh/goauthentik/platform?style=for-the-badge)](https://codecov.io/gh/goauthentik/platform)
[![CI Build status](https://img.shields.io/github/actions/workflow/status/goauthentik/platform/test.yml?branch=main&style=for-the-badge)](https://github.com/goauthentik/platform/actions)

# authentik Platform

> [!CAUTION]
> The authentik Platform is in a pre-alpha state and features/behaviors might change without notice. Use at your own risk.

## Verifying a release

Each [release](https://github.com/goauthentik/platform/releases) has a `SHA256SUMS` file with the SHA-256 checksum of every other file. Download it next to the files and run:

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

On macOS, use `shasum -a 256 --check --ignore-missing SHA256SUMS`.

`SHA256SUMS.asc` is its signature, made with the same key that signs the [package repositories](https://pkg.goauthentik.io). To check it:

```sh
curl -fsSL https://pkg.goauthentik.io/keys/gpg-key.asc | gpg --import
gpg --verify SHA256SUMS.asc SHA256SUMS
```

Every file also has a build provenance attestation, which shows that it was built by this repository's release workflow. Verify a file with the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify authentik_chrome.zip --repo goauthentik/platform
```

## Development

The primary supported development environment is the devcontainer included with this repo. It runs next to a test machine container (`containers/test`, built by `make containers/test/local-build`) and a local authentik on port 9123.

- `make test-full` builds every Linux component, installs it on the test machine and SSHes into it.
- `make test-join` enrolls the test machine into the local authentik.
- `make test-shell` opens a root shell on the test machine, and `make test-ssh` logs in as `akadmin`.

The local agent is required for most testing; create a new terminal and run `./bin/agent/ak-agent`.

Run `make help` for every target. The common ones:

| Command | What it does |
| --- | --- |
| `make gen` | Regenerate protobuf bindings (Rust, Go, Python, Swift) from `protobuf/` |
| `make lint` | shellcheck, JS lint, rustfmt, clippy and cargo-deny |
| `make lint-fix` | rustfmt and `clippy --fix` |
| `make ci-test-rust` | Rust unit tests for the whole workspace with coverage, as CI runs them |
| `make <dir>/test` | Tests for one crate, e.g. `make ak-sysd/test` |
| `make test-e2e` | End-to-end tests in `ak-platform-e2e` against a local authentik |

### Tools

On every platform:

- Rust via `rustup` (the toolchain is pinned in `rust-toolchain.toml`), plus nightly `rustfmt`
- `cargo-nextest` and `cargo-llvm-cov` for tests, `cargo-deny` for lint
- CMake, for the osquery build in `ak-platform-facts` and for `aws-lc-sys`
- Node.js ≥ 24 and pnpm, for `browser-ext`, `ak-agent-desktop` and `ak-cli/ui`
- `protoc`, Go and `uv` for `make gen`
- `shellcheck`

### macOS Dependencies

Xcode, plus:

```shell
brew install gmake rustup cmake protobuf node pnpm go uv shellcheck cargo-nextest cargo-llvm-cov cargo-deny
```

### Linux Dependencies

```shell
sudo apt-get install build-essential cmake pkg-config libpam0g-dev libudev-dev libdbus-1-dev libtss2-dev \
    libgtk-4-dev libadwaita-1-dev libpolkit-agent-1-dev \
    libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf shellcheck
```

(`make ci-install-deps` installs the same set, without CMake and shellcheck.)

osquery is built against the [osquery toolchain](https://github.com/osquery/osquery-toolchain), extracted to `/usr/local/osquery-toolchain` (see `.github/actions/setup-toolchain`). The devcontainer already has it.

### Windows Dependencies

```powershell
winget install -e --id GnuWin32.Make
winget install -e --id Kitware.CMake
winget install -e --id Rustlang.Rustup
. 'C:\Program Files\Git\bin\bash.exe'
source "hack/windows/setup.sh"
```

CMake is required by the osquery and `aws-lc-sys` build scripts, not by any C++ project in this repo.

### Targets

#### `ak-pam/%`

PAM module (`pam_authentik.so`), built in Rust. **Linux only** (ubuntu-26.04, ubuntu-26.04-arm).

Requirements: Rust toolchain, `libpam0g-dev`, `libudev-dev`. Requires sysd agent running at login time.

#### `ak-nss/%`

NSS module (`libnss_authentik.so`), built in Rust. **Linux only** (ubuntu-26.04, ubuntu-26.04-arm).

Requirements: Rust toolchain. Requires sysd agent running.

#### `ak-browser-support/%`

Native messaging host binary (`ak-browser-support`), built in Rust. Bridges the browser extension to the local agent. Runs on macOS, Linux, and Windows.

Requirements: Rust toolchain.

#### `ak-cli/%`

CLI tool (`ak`), built in Rust. Used to interact with the agent. Runs on macOS, Linux, and Windows.

Requirements: Rust toolchain.

#### `ak-sysd/%`

System agent daemon (`ak-sysd`), built in Rust. Runs on macOS, Linux, and Windows.

Requirements: Rust toolchain.

#### `ak-agent/%`

Per-user local agent (`ak-agent`), built in Rust. Runs on macOS, Linux, and Windows.

Requirements: Rust toolchain.

#### `ak-platform-authz-polkit/%`

authentik's own authorization prompt for Linux (`ak-platform-authz-polkit`), built in Rust with GTK 4 and libadwaita. **Linux only** (ubuntu-26.04, ubuntu-26.04-arm). Ships with `ak-agent` and `ak-agent-desktop-gtk`, which start it for each prompt when `experimental.custom_prompt` is on. It registers with polkit for the agent's process only, so the desktop's own dialog stays in charge of everything else, and is used instead if the prompt can't start.

Requirements: Rust toolchain, `libgtk-4-dev`, `libadwaita-1-dev` (1.4), `libpolkit-agent-1-dev`.

To try it without an agent:

```shell
cargo build -p ak-platform-authz-polkit
AK_CUSTOM_PROMPT=1 AK_POLKIT_AGENT=<target dir>/debug/ak-platform-authz-polkit \
    cargo run -p ak-platform-authz --example authz_prompt
```

#### `ak-agent-desktop/%`

Desktop/systray app (`ak-agent-desktop`), built with Tauri (Rust + TypeScript). No longer shipped: Linux uses `ak-agent-desktop-gtk`, macOS `ak-agent-desktop-macos` and Windows `ak-agent-desktop-winui`. Its icons are still used by the packages.

Requirements: Rust toolchain, Node.js ≥ 24 and pnpm. On Linux, `libwebkit2gtk-4.1-dev`, `libappindicator3-dev`, `librsvg2-dev`, and `patchelf`.

#### `ak-agent-desktop-gtk/%`

Desktop/tray app for Linux, built in Rust with GTK 4 and libadwaita. **Linux only** (ubuntu-26.04, ubuntu-26.04-arm). The `authentik-agent-desktop` package installs it as `ak-agent-desktop`. When `ak-sysd` starts it at login it stays in the tray; starting it again opens the window. GNOME only shows the tray icon with the AppIndicator extension.

Requirements: Rust toolchain, `libgtk-4-dev` (4.14), `libadwaita-1-dev` (1.5), `libdbus-1-dev`, and `libtss2-dev`.

#### `ak-agent-desktop-macos/%`

Desktop/menu bar app for macOS 15 and later, built in Swift with SwiftUI. **macOS only**. The agent itself runs in the app's process: this crate links it into a static library, with uniffi Swift bindings generated into `app/Generated/` (not checked in).

`build` puts the executable in `bin/agent-desktop-macos/`, and `vpkg/macos` bundles it as `ak-agent-desktop`. `dev` runs a debug build from a bundle of its own, `authentik Agent Dev.app`, with a separate configuration. Run `lint-fix` to format the Swift sources.

Requirements: Rust toolchain and Xcode 26 or later.

#### `ak-agent-desktop-winui/%`

Desktop/systray app for Windows, built in Rust with WinUI 3 (`windows-reactor`). **Windows only**. The installer ships it as `ak-agent-desktop.exe`.

`build` puts the executable in `bin/agent-desktop-winui/` and the Windows App Runtime it needs in `bin/agent-desktop-winui/runtime/`; the first build downloads the runtime from NuGet. `dev` uses the installed Windows App Runtime 2 instead.

Requirements: Rust toolchain and MSVC build tools.

#### `browser-ext/%`

Browser extension for Chrome, Edge, and Firefox, built with TypeScript and Rollup. Produces zip packages per browser under `bin/browser-ext/`. Requires local agent running at runtime.

Requirements: Node.js ≥ 24 (version from `browser-ext/package.json`).

#### `ee/psso/%`

SSO extension (`PSSO.appex`) and its container app, built with Xcode and Swift. **macOS, iOS and iPadOS**, built on macos-26.

- On macOS the extension does Platform SSO, and Enterprise SSO for endpoint flows. It talks to `ak-sysd` over the bridge, and hands an existing Platform SSO session to the browser instead of showing the flow.
- On iOS and iPadOS there is no `ak-sysd`, so the extension and app embed `ak-sysd-core` instead. The app enrolls the device from the MDM managed app configuration (`URL` and `RegistrationToken`) or a manually entered URL.

`example.mobileconfig` (macOS) and `example-ios.mobileconfig` are example MDM profiles. See `ee/psso/README.md` for loading the extension and reading its logs.

Requirements: Xcode, `swift-format`, and `protoc` with the `grpc-swift-2` plugin (for protobuf generation). `build` and `test` first run the `sysd-core` target, which uses rustup to add the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets and builds `ak-sysd-core` into `ee/psso/SysdCore/` (an xcframework plus uniffi Swift bindings, not checked in). Set `SYSD_CORE_IOS_TARGETS=` to skip the iOS slices when only building for macOS, as CI does. Code signing is required for distribution; local builds can skip it by passing `XCB_EXTRA_ARGS='CODE_SIGN_IDENTITY="" CODE_SIGNING_REQUIRED=NO'`.

#### `ee/wcp/%`

Windows Credential Provider (Enterprise Edition), built in Rust. **Windows only** (windows-2025, x86\_64). Produces `ak_cred_provider.dll` (the credential provider itself) and `ak_browser.exe` (the host that renders the sign-in flow through the machine's Microsoft Edge WebView2 runtime) in `bin/wcp/`.

Four workspace crates live under `ee/wcp/`, all Windows-only except `wire`:

| Directory | Crate | Artifact |
| --- | --- | --- |
| `wire/` | `ak-ee-wcp-wire` | shared DLL↔host wire types |
| `credprovider/` | `ak-ee-wcp` | `ak_cred_provider.dll` |
| `browser-host/` | `ak-ee-wcp-browser-host` | `ak_browser.exe` |
| `e2e/` | `ak-ee-wcp-e2e` | tests only (see `ee/wcp/e2e/README.md`) |

Because they are Windows-only, `make lint` excludes all but `wire` off Windows; `make ee/wcp/lint` covers them on Windows.

Requirements: Rust toolchain (`x86_64-pc-windows-msvc`), MSVC build tools, CMake and GnuWin32 Make. The WebView2 runtime ships with Windows. Run `hack/windows/setup.sh` first to configure the required paths.

#### `vpkg/macos/%`

macOS installer package (`authentik Agent Installer.pkg`). Assembles pre-built binaries (ak-agent-desktop-macos, ak-sysd, ak-cli, ak-browser-support, PSSO.appex) into an app bundle, signs it, and produces a distributable `.pkg`. **macOS only**.

Requirements: Pre-built outputs from `ak-agent-desktop-macos/build`, `ak-sysd/build`, `ak-cli/build`, `ak-browser-support/build`, and `ee/psso/build` (`make vpkg/macos/local` builds them all). Apple code-signing certificate and provisioning profile in `~/Library/Developer/Xcode/UserData/Provisioning Profiles/`. macOS built-in tools: `codesign`, `pkgbuild`, `productbuild`.

#### `vpkg/windows/%`

Windows installer package (`authentik Agent Installer.msi`), built with `dotnet`. **Windows only**.

Requirements: Pre-built outputs from `ak-agent-desktop-winui/build`, `ak-sysd/build`, `ak-cli/build`, `ak-browser-support/build`, and `ee/wcp/build` (`make vpkg/windows/local` builds them all). `dotnet` SDK.

#### `vpkg/linux/%`

Linux DEB, RPM and Arch Linux packages, produced via `nfpm`. **Linux only** (ubuntu-26.04, ubuntu-26.04-arm).

Requirements: Pre-built outputs from `ak-cli/build`, `ak-sysd/build`, `ak-agent/build`, `ak-agent-desktop-gtk/build`, `ak-browser-support/build`, `ak-nss/build`, `ak-pam/build`, and `ak-platform-authz-polkit/build`. `nfpm` on `PATH`. Packages produced: `authentik-cli`, `authentik-sysd`, `authentik-agent`, `authentik-agent-desktop`, `libnss-authentik`, `libpam-authentik`.

#### `containers/builder/%`

Builder Docker image with the pinned Rust toolchain, used for the Linux builds in CI.

Requirements: Docker.

#### `containers/selenium/%`

Selenium test Docker container.

Requirements: Docker.

#### `containers/test/%`

General test Docker container, used by devcontainer integration tests.

Requirements: Docker.

#### `containers/e2e/%`

End-to-end test Docker container.

Requirements: Docker.

#### `containers/ssh/%`

SSH server container with the authentik packages installed, for testing SSH logins.

Requirements: Docker.

### Libraries

Workspace crates without a package of their own:

| Crate | Purpose |
| --- | --- |
| `ak-platform` | Shared config, paths, gRPC sockets, HTTP client and generated protobuf bindings |
| `ak-platform-authz` | Local authorization prompts (Touch ID, polkit, Windows Hello) |
| `ak-platform-authz-caller` | Identifies the process chain behind a socket peer for those prompts |
| `ak-platform-authz-macos` | Swift Touch ID prompt for macOS |
| `ak-platform-facts` | Device facts for checkins, mostly from an embedded osquery (left out on iOS and Android) |
| `ak-platform-keyring` | OS keyring access (Keychain, Secret Service, Windows Credential Manager, Android Keystore) |
| `ak-sysd-core` | In-process sysd for iOS and Android, exposed through uniffi: enrollment, checkins and device-signed tokens for endpoint flows |
| `ak-platform-serde-policy` | Admin-enforced policy from MDM profiles, the registry or `/etc` |
| `ak-flow-executor` | Runs authentik flows headlessly |
| `ak-api-cli`, `ak-api-cli-gen` | `ak api`'s command tree, generated from the authentik API client at build time |
| `ak-meta`, `ak-meta-macros` | Version, build info and Sentry setup |
| `ak-platform-e2e` | End-to-end tests (`make test-e2e`) |

`api/` holds Go and Python clients for the public agent API (see `api/README.md`).
