use std::time::Duration;

use eyre::{Context, ContextCompat, Result, bail};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::vm::{Console, VIRTUAL_MACHINE, Vm, image_alias_exists};
use crate::{exec_command, local_authentik_url, lookup_repo_dir, must_exec, package_file};

/// Where instrumented binaries and PAM/NSS modules write `.profraw` in the VM.
/// Not under /tmp, which may be a tmpfs and is cleared on boot.
pub(crate) const PROFILE_DIR: &str = "/var/lib/ak-coverage/rs";
const PACKAGES: [&str; 5] = ["sysd", "cli", "agent", "nss", "pam"];

/// A fresh Ubuntu VM (via Incus) with the packaged debs installed, booted from
/// a base image that is built once per set of debs.
pub struct TestMachine {
    pub(crate) vm: Vm,
    /// authentik as reachable from inside the VM.
    pub authentik_url: String,
}

impl TestMachine {
    pub async fn new() -> Result<Self> {
        let alias = base_image().await.wrap_err("failed to build base image")?;
        // Phase timings: visible for the smoke VM in `build_base_image`.
        let start = std::time::Instant::now();
        let name = format!("ak-e2e-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let vm = Vm::launch(
            name,
            VIRTUAL_MACHINE,
            json!({ "type": "image", "alias": alias }),
        )
        .await?;
        tracing::info!(vm = vm.name, secs = start.elapsed().as_secs(), "agent up");

        // authentik runs on the host, reachable via the Incus bridge.
        let gw = vm.host_address().await?;
        tracing::info!(vm = vm.name, secs = start.elapsed().as_secs(), "network up");
        let port = url::Url::parse(&local_authentik_url())?
            .port_or_known_default()
            .context("authentik port")?;
        let tm = TestMachine {
            vm,
            authentik_url: format!("http://{gw}:{port}"),
        };

        // Wait for ak-sysd to be healthy (mirrors Go's wait.ForExec)
        for attempt in 0..20 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let (exit_code, _) = exec_command(&tm, "/usr/bin/ak-sysd version", &[]).await?;
            if exit_code == 0 {
                tracing::info!(secs = start.elapsed().as_secs(), "ak-sysd up");
                return Ok(tm);
            }
        }
        bail!("ak-sysd not ready after 60 seconds")
    }

    /// The VM's serial console, where a getty runs like on real hardware.
    pub async fn console(&self) -> Result<Console> {
        self.vm.console().await
    }

    /// Stops the services so they flush their profiles, then copies every
    /// `.profraw` to where `make test-e2e-convert` picks them up.
    async fn collect_coverage(&self) -> Result<()> {
        must_exec(self, "systemctl stop ak-sysd ak-agent", &[]).await?;
        let vm = &self.vm;
        let local = lookup_repo_dir("ak-platform-e2e/coverage/rs");
        std::fs::create_dir_all(&local)?;
        for file in must_exec(self, &format!("ls {PROFILE_DIR}"), &[])
            .await?
            .lines()
        {
            let data = vm.pull(&format!("{PROFILE_DIR}/{file}")).await?;
            std::fs::write(local.join(format!("{}-{file}", vm.name)), data)?;
        }
        Ok(())
    }

    async fn teardown(&self) -> Result<()> {
        let start = std::time::Instant::now();
        // Logged for debugging failed tests.
        exec_command(self, "journalctl --no-pager", &[]).await?;
        let coverage = self.collect_coverage().await;
        tracing::info!(secs = start.elapsed().as_secs(), "coverage collected");
        self.vm.delete().await?;
        tracing::info!(secs = start.elapsed().as_secs(), "vm deleted");
        coverage
    }
}

impl Drop for TestMachine {
    fn drop(&mut self) {
        tokio::task::block_in_place(|| {
            tracing::info!("Test machine cleanup");
            // Don't panic here: this may run while already unwinding from a
            // failed test, and a panic during unwind aborts the process.
            if let Err(err) = tokio::runtime::Handle::current().block_on(self.teardown()) {
                tracing::warn!("test machine teardown failed: {:#}", err);
            }
        });
    }
}

/// Provisions the base image; part of the image key, so edits rebuild it.
const PROVISION: &str = include_str!("../provision.sh");

/// Returns the alias of a local image with the current debs installed,
/// building it first if needed. Keyed by the debs and [`PROVISION`].
///
/// ponytail: no locking; relies on e2e tests running one at a time
/// (`--test-threads 1`). Old images are left behind locally.
pub async fn base_image() -> Result<String> {
    let version = std::env::var("AK_E2E_UBUNTU_VERSION").unwrap_or_else(|_| "24.04".into());
    // `cloud` or `desktop`, see images.linuxcontainers.org.
    let variant = std::env::var("AK_E2E_UBUNTU_VARIANT").unwrap_or_else(|_| "cloud".into());
    let mut hash = Sha256::new();
    hash.update(PROVISION);
    let mut debs = Vec::new();
    for pkg in PACKAGES {
        let path = package_file(pkg, "deb")?;
        let data = std::fs::read(&path)?;
        hash.update(&data);
        let file = path.file_name().context("deb name")?.to_string_lossy();
        debs.push((format!("/root/{file}"), data));
    }
    let alias = format!(
        "ak-e2e-{}-{variant}-{}",
        version.replace('.', ""),
        &hex::encode(hash.finalize())[..12]
    );
    if image_alias_exists(&alias).await? {
        return Ok(alias);
    }

    tracing::info!(alias, "building base image");
    let builder = Vm::launch(
        format!("{alias}-build"),
        VIRTUAL_MACHINE,
        json!({
            "type": "image",
            "alias": format!("ubuntu/{version}/{variant}"),
            "server": "https://images.linuxcontainers.org",
            "protocol": "simplestreams",
        }),
    )
    .await?;
    let result = async {
        for (dst, data) in debs {
            builder.push(data, &dst).await?;
        }
        let (code, stdout, stderr) = builder
            .exec(PROVISION, &[("PROFILE_DIR", PROFILE_DIR)])
            .await?;
        tracing::info!("provisioning output:\n{stdout}{stderr}");
        if code != 0 {
            bail!("provisioning exited with {code}:\n{stdout}{stderr}");
        }
        // A clean shutdown, so everything provisioned is on disk before publishing.
        builder.stop(false).await?;
        builder.publish(&alias).await
    }
    .await;
    builder.delete().await?;
    result.map(|_| alias)
}
