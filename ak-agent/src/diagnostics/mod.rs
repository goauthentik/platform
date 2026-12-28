//! Health checks and the state behind them, for the desktop app's Diagnostics page.

use std::{path::Path, time::Duration};

use ak_platform::{
    client::{
        domain::{self, Domain},
        sysd::Client,
    },
    generated::{
        agent_ctrl::{Profile, ProfileStatus},
        ping::capabilities_response::Capability,
    },
    http::client_builder,
    paths::{
        AgentSocketID, SysdSocketID, agent_socket_path, sysd_config_file, sysd_socket_path,
        sysd_state_file, xdg_config_path,
    },
    version::{ComponentVersion, ping_component},
};
use chrono::{DateTime, Utc};
use eyre::{OptionExt as _, Result, bail};
use serde::Serialize;
use tokio::process::Command;

use crate::{Agent, config::DpopKeyBackend, dpop::thumbprint};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::logs;
#[cfg(target_os = "macos")]
pub use macos::{logs, reregister_app};
#[cfg(target_os = "windows")]
pub use windows::logs;

/// Tokens are checked against the local clock, so more drift than this breaks authentication.
const MAX_CLOCK_SKEW_SECS: i64 = 60;
/// Log lines shown at most, newest last.
const MAX_LOG_LINES: usize = 500;

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Ok,
    Warning,
    Error,
}

#[derive(Serialize)]
pub(crate) struct Check {
    status: Status,
    title: String,
    detail: String,
    /// A fix the page can offer, by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
}

impl Check {
    fn new(status: Status, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            status,
            title: title.into(),
            detail: detail.into(),
            action: None,
        }
    }

    #[cfg(target_os = "macos")]
    fn with_action(mut self, action: &'static str) -> Self {
        self.action = Some(action);
        self
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppInfo {
    version: String,
    debug_build: bool,
    os: String,
    executable: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SysdInfo {
    #[serde(flatten)]
    version: ComponentVersion,
    capabilities: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DomainInfo {
    #[serde(flatten)]
    domain: Domain,
    /// Seconds this device's clock is ahead of the domain's authentik.
    clock_skew_secs: Option<i64>,
    reach_error: Option<String>,
}

/// A profile's `DPoP` key. Only public details: the thumbprint identifies the
/// key the server bound the profile's tokens to.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DpopInfo {
    profile: String,
    backend: DpopKeyBackend,
    /// Where the private key is kept, e.g. `"Secure Enclave"`.
    storage: Option<String>,
    /// Whether hardware (Secure Enclave, TPM) protects the private key.
    hardware_protected: bool,
    thumbprint: Option<String>,
    error: Option<String>,
}

impl DpopInfo {
    async fn gather(agent: &Agent) -> Vec<Self> {
        let cfg = agent.cfg.read().await;
        let mut keys: Vec<_> = cfg
            .profiles
            .iter()
            .map(|(name, profile)| {
                let mut info = Self {
                    profile: name.clone(),
                    backend: profile.dpop_key_backend,
                    storage: None,
                    hardware_protected: false,
                    thumbprint: None,
                    error: None,
                };
                let key = profile.dpop_signer(name).and_then(|s| {
                    s.map(|s| Ok((s.storage(), s.hardware_protected(), thumbprint(s.as_ref())?)))
                        .transpose()
                });
                match key {
                    Ok(Some((storage, hardware_protected, thumbprint))) => {
                        info.storage = Some(storage);
                        info.hardware_protected = hardware_protected;
                        info.thumbprint = Some(thumbprint);
                    }
                    Ok(None) => {}
                    Err(e) => info.error = Some(format!("{e:#}")),
                }
                info
            })
            .collect();
        keys.sort_by(|a, b| a.profile.cmp(&b.profile));
        keys
    }

    fn check(&self) -> Option<Check> {
        let name = &self.profile;
        if let Some(e) = &self.error {
            return Some(Check::new(
                Status::Error,
                format!("Profile \"{name}\" can't use its DPoP key"),
                format!("Its tokens are bound to the key, so they can't be renewed: {e}"),
            ));
        }
        match self.backend {
            DpopKeyBackend::Software => Some(Check::new(
                Status::Warning,
                format!("Profile \"{name}\" has a software DPoP key"),
                "The key is stored with the agent's config. Sign in again to move it into \
                 hardware where the device supports it.",
            )),
            DpopKeyBackend::Hardware if !self.hardware_protected => Some(Check::new(
                Status::Warning,
                format!("Profile \"{name}\"'s DPoP key isn't hardware-protected"),
                format!(
                    "No Secure Enclave or TPM is usable, so it's kept in the {}.",
                    self.storage.as_deref().unwrap_or("OS keyring")
                ),
            )),
            DpopKeyBackend::None | DpopKeyBackend::Hardware => None,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct PathInfo {
    label: &'static str,
    path: String,
    exists: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    checks: Vec<Check>,
    app: AppInfo,
    sysd: SysdInfo,
    domains: Vec<DomainInfo>,
    domains_error: Option<String>,
    profiles: Vec<Profile>,
    dpop: Vec<DpopInfo>,
    paths: Vec<PathInfo>,
    #[cfg(target_os = "macos")]
    macos: macos::MacOs,
    #[cfg(target_os = "linux")]
    linux: linux::Linux,
    #[cfg(target_os = "windows")]
    windows: windows::Windows,
}

impl Report {
    pub async fn gather(agent: &Agent) -> Self {
        let mut checks = Vec::new();

        let sysd = SysdInfo {
            version: ping_component(sysd_socket_path(SysdSocketID::Default)).await,
            capabilities: capabilities().await,
        };
        checks.push(match &sysd.version.error {
            None => Check::new(
                Status::Ok,
                "sysd is running",
                format!(
                    "Version {}",
                    sysd.version.version.as_deref().unwrap_or("unknown")
                ),
            ),
            Some(e) => Check::new(Status::Error, "sysd is not reachable", e),
        });

        let (domains, domains_error) = match domain::list().await {
            Ok(list) => {
                let mut domains = Vec::new();
                for d in list {
                    domains.push(DomainInfo::check(d).await);
                }
                (domains, None)
            }
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        Self::domain_checks(&mut checks, &domains, domains_error.as_deref());

        let profiles = agent.list_profiles().await;
        for p in &profiles {
            match ProfileStatus::try_from(p.status) {
                Ok(ProfileStatus::Active) => {}
                Ok(ProfileStatus::ReauthRequired) => checks.push(Check::new(
                    Status::Warning,
                    format!("Profile \"{}\" needs to sign in again", p.name),
                    "Its session expired, so tokens and SSH certificates can't be renewed.",
                )),
                _ => checks.push(Check::new(
                    Status::Error,
                    format!("Profile \"{}\" failed", p.name),
                    "The agent couldn't renew its session, see the agent's log.",
                )),
            }
        }

        let dpop = DpopInfo::gather(agent).await;
        checks.extend(dpop.iter().filter_map(DpopInfo::check));

        #[cfg(target_os = "macos")]
        let macos = {
            let active = domains.iter().find(|d| d.domain.active);
            macos::MacOs::gather(active.map(|d| d.domain.url.as_str()), &mut checks).await
        };
        #[cfg(target_os = "linux")]
        let linux = linux::Linux::gather(&mut checks).await;
        #[cfg(target_os = "windows")]
        let windows = windows::Windows::gather(&sysd.capabilities, &mut checks);

        Self {
            checks,
            app: AppInfo {
                version: ak_meta::full_version(),
                debug_build: cfg!(debug_assertions),
                os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
                executable: std::env::current_exe()
                    .ok()
                    .map(|p| p.display().to_string()),
            },
            sysd,
            domains,
            domains_error,
            profiles,
            dpop,
            paths: paths(),
            #[cfg(target_os = "macos")]
            macos,
            #[cfg(target_os = "linux")]
            linux,
            #[cfg(target_os = "windows")]
            windows,
        }
    }

    fn domain_checks(checks: &mut Vec<Check>, domains: &[DomainInfo], error: Option<&str>) {
        if let Some(e) = error {
            checks.push(Check::new(Status::Error, "Can't list domains", e));
            return;
        }
        if domains.is_empty() {
            checks.push(Check::new(
                Status::Warning,
                "Not joined to a domain",
                "Device features such as Platform SSO need this device to join a domain.",
            ));
            return;
        }
        if !domains.iter().any(|d| d.domain.active) {
            checks.push(Check::new(
                Status::Error,
                "No usable domain",
                "Every domain is disabled or has no token, rejoin it.",
            ));
        }
        for d in domains {
            let name = &d.domain.name;
            if d.domain.healthy != Some(true) {
                checks.push(Check::new(
                    Status::Error,
                    format!("Domain \"{name}\" is unhealthy"),
                    "sysd's last check against authentik failed, see the sysd log.",
                ));
            }
            match (d.clock_skew_secs, &d.reach_error) {
                (_, Some(e)) => checks.push(Check::new(
                    Status::Error,
                    format!("Can't reach \"{name}\""),
                    e,
                )),
                (Some(skew), None) if skew.abs() > MAX_CLOCK_SKEW_SECS => {
                    checks.push(Check::new(
                        Status::Error,
                        format!("Clock is off from \"{name}\""),
                        format!(
                            "This device's clock is {skew}s off from authentik, more than \
                             {MAX_CLOCK_SKEW_SECS}s, so tokens are rejected."
                        ),
                    ));
                }
                (skew, None) => checks.push(Check::new(
                    Status::Ok,
                    format!("Domain \"{name}\" is reachable"),
                    format!("Clock skew {}s", skew.unwrap_or_default()),
                )),
            }
        }
    }
}

impl DomainInfo {
    async fn check(domain: Domain) -> Self {
        let (clock_skew_secs, reach_error) = match clock_skew(&domain.url).await {
            Ok(skew) => (Some(skew), None),
            // `{:#}` keeps the cause chain, which is where TLS errors are.
            Err(e) => (None, Some(format!("{}: {e:#}", domain.url))),
        };
        Self {
            domain,
            clock_skew_secs,
            reach_error,
        }
    }
}

async fn clock_skew(url: &str) -> Result<i64> {
    let res = client_builder()
        .build()?
        .get(format!("{}/-/health/live/", url.trim_end_matches('/')))
        .timeout(Duration::from_secs(5))
        .send()
        .await?;
    let date = res
        .headers()
        .get("date")
        .ok_or_eyre("response has no Date header")?
        .to_str()?;
    let server = DateTime::parse_from_rfc2822(date)?;
    Ok(Utc::now()
        .signed_duration_since(server.with_timezone(&Utc))
        .num_seconds())
}

async fn capabilities() -> Vec<String> {
    let Ok(client) = Client::new(SysdSocketID::Default).await else {
        return Vec::new();
    };
    match client.ping().capabilities(()).await {
        Ok(res) => res
            .into_inner()
            .capabilities
            .into_iter()
            .map(|c| {
                Capability::try_from(c)
                    .map_or_else(|_| c.to_string(), |c| c.as_str_name().to_owned())
            })
            .collect(),
        Err(e) => {
            tracing::debug!("failed to fetch sysd capabilities: {e}");
            Vec::new()
        }
    }
}

fn paths() -> Vec<PathInfo> {
    let mut paths = vec![
        (
            "Agent config",
            xdg_config_path("config.json").unwrap_or_default(),
        ),
        ("sysd config", sysd_config_file().for_current()),
        ("sysd state", sysd_state_file().for_current()),
        (
            "sysd socket",
            sysd_socket_path(SysdSocketID::Default).for_current(),
        ),
        (
            "sysd control socket",
            sysd_socket_path(SysdSocketID::CTRL).for_current(),
        ),
    ];
    for (label, id) in [
        ("Agent socket", AgentSocketID::Default),
        ("SSH agent socket", AgentSocketID::SSH),
    ] {
        if let Ok(p) = agent_socket_path(id) {
            paths.push((label, p.for_current()));
        }
    }
    #[cfg(target_os = "macos")]
    paths.push((
        "sysd log",
        "/Library/Logs/io.goauthentik/sysd.log".to_owned(),
    ));
    #[cfg(target_os = "linux")]
    paths.extend([
        ("sysd logs", "/var/log/authentik".to_owned()),
        (
            "sshd authorized keys",
            "/etc/ssh/sshd_config.d/authentik-authorized-keys.conf".to_owned(),
        ),
    ]);
    paths
        .into_iter()
        .map(|(label, path)| PathInfo {
            exists: !path.is_empty() && Path::new(&path).exists(),
            label,
            path,
        })
        .collect()
}

/// Runs `program`, failing with its stderr if it exits unsuccessfully.
async fn run(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).args(args).output().await?;
    if !out.status.success() {
        bail!(
            "{program} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The last [`MAX_LOG_LINES`] lines of `out`.
fn tail(out: &str) -> String {
    let skip = out.lines().count().saturating_sub(MAX_LOG_LINES);
    out.lines().skip(skip).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_last_lines() {
        let out = (0..MAX_LOG_LINES + 10)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let tailed = tail(&out);
        assert_eq!(tailed.lines().count(), MAX_LOG_LINES);
        assert_eq!(tailed.lines().next(), Some("10"));
    }
}
