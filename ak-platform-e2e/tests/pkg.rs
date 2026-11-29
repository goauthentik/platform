#![cfg(unix)]

//! Package install smoke tests across distros, each on a fresh cloud image.

use ak_platform_e2e::package_file;
use ak_platform_e2e::test_init;
use ak_platform_e2e::vm::{CONTAINER, VIRTUAL_MACHINE, Vm};
use eyre::{ContextCompat, Result, bail};
use serde_json::json;
use uuid::Uuid;

/// Installed one at a time, in dependency order (the rpm pam package requires nss).
const PACKAGES: [&str; 5] = ["cli", "agent", "sysd", "nss", "pam"];

/// Boots `alias` from images.linuxcontainers.org and installs each `ext`
/// (`deb`/`rpm`) package.
async fn install_all(alias: &str, kind: &str, ext: &str) -> Result<()> {
    let install = if ext == "deb" {
        "dpkg -i"
    } else {
        "yum install -y"
    };
    let name = format!("ak-e2e-pkg-{}", &Uuid::new_v4().simple().to_string()[..12]);
    let source = json!({
        "type": "image",
        "alias": alias,
        "server": "https://images.linuxcontainers.org",
        "protocol": "simplestreams",
    });
    let vm = Vm::launch(name, kind, source).await?;
    let result = async {
        // Containers have no cloud-init to wait on; yum needs DNS for its repos.
        vm.host_address().await?;
        // cloud-init holds the package manager lock on first boot. Its exit
        // code is non-zero for recoverable warnings, so only wait on it.
        vm.exec(
            "command -v cloud-init >/dev/null && cloud-init status --wait",
            &[],
        )
        .await?;
        for pkg in PACKAGES {
            let src = package_file(pkg, ext)?;
            let file = src.file_name().context("package name")?.to_string_lossy();
            let dst = format!("/root/{file}");
            vm.push(std::fs::read(&src)?, &dst).await?;
            let (code, stdout, stderr) = vm.exec(&format!("{install} {dst}"), &[]).await?;
            if code != 0 {
                bail!("{install} {file} on {alias} exited with {code}:\n{stdout}{stderr}");
            }
        }
        Ok(())
    }
    .await;
    vm.delete().await?;
    result
}

/// One test per image, so nextest can run them in parallel. VMs unless a
/// kind is given.
macro_rules! pkg_test {
    ($name:ident, $alias:literal, $ext:literal) => {
        pkg_test!($name, $alias, $ext, VIRTUAL_MACHINE);
    };
    ($name:ident, $alias:literal, $ext:literal, $kind:expr) => {
        #[tokio::test(flavor = "multi_thread")]
        async fn $name() {
            test_init();
            install_all($alias, $kind, $ext)
                .await
                .unwrap_or_else(|e| panic!("{}: {e:?}", $alias));
        }
    };
}

pkg_test!(deb_ubuntu_2404, "ubuntu/24.04/cloud", "deb");
pkg_test!(deb_ubuntu_2604, "ubuntu/26.04/cloud", "deb");
pkg_test!(deb_debian_13, "debian/13/cloud", "deb");
// Closest to RHEL/UBI, which isn't published on the image server.
pkg_test!(rpm_rocky_10, "rockylinux/10/cloud", "rpm");
pkg_test!(rpm_alma_10, "almalinux/10/cloud", "rpm");
// Only published as a container image.
pkg_test!(rpm_amazon_2023, "amazonlinux/2023", "rpm", CONTAINER);
