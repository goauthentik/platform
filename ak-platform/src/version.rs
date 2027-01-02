//! Component versions, the update check and the startup ping.

use std::time::{Duration, Instant};

use semver::Version;
use sha2::{Digest as _, Sha512};
use tokio::sync::Mutex;

use crate::{
    generated::ping::ping_client::PingClient,
    grpc::grpc_endpoint,
    http::ReqwestResponseError as _,
    paths::{SysdSocketID, sysd_socket_path},
    string::PlatformString,
};

const VERSION_URL: &str = "https://version.goauthentik.io/versions/platform/latest.json";
const ANALYTICS_URL: &str = "https://goauthentik.io/api/event";
const CHECK_INTERVAL: Duration = Duration::from_hours(24);

/// Cached so the UI refreshing doesn't hit version.goauthentik.io every time.
static LATEST: Mutex<Option<(Instant, Option<StableVersion>)>> = Mutex::const_new(None);

#[derive(serde::Deserialize)]
struct VersionInfo {
    stable: StableVersion,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StableVersion {
    pub version: String,
    #[serde(default)]
    pub changelog_url: String,
}

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComponentVersion {
    pub version: Option<String>,
    pub server_version: Option<String>,
    pub error: Option<String>,
}

#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Versions {
    pub agent: String,
    pub sysd: ComponentVersion,
    /// Set only when upstream has a newer release than this build.
    pub update: Option<StableVersion>,
}

pub async fn versions(update_check: bool) -> Versions {
    let sysd = ping_component(sysd_socket_path(SysdSocketID::Default)).await;
    let update = if update_check {
        latest_version().await
    } else {
        None
    };
    Versions {
        agent: ak_meta::full_version(),
        sysd,
        update: update.filter(|l| is_newer(&l.version, &ak_meta::version())),
    }
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "true" || v == "1")
}

async fn latest_version() -> Option<StableVersion> {
    if env_flag("AUTHENTIK_DISABLE_UPDATE_CHECK") {
        return None;
    }
    let mut cached = LATEST.lock().await;
    if let Some((at, v)) = cached.as_ref()
        && at.elapsed() < CHECK_INTERVAL
    {
        return v.clone();
    }
    let fetched = async {
        let info: VersionInfo = crate::http::client_builder()
            .build()?
            .get(VERSION_URL)
            .send()
            .await?
            .error_with_response()
            .await?
            .json()
            .await?;
        eyre::Ok(info.stable)
    }
    .await
    .inspect_err(|e| tracing::debug!("version check failed: {e:?}"))
    .ok();
    *cached = Some((Instant::now(), fetched.clone()));
    fetched
}

/// Anything unparseable (e.g. dev builds' "Next") is never outdated.
fn is_newer(upstream: &str, local: &str) -> bool {
    match (Version::parse(upstream), Version::parse(local)) {
        (Ok(u), Ok(l)) => u > l,
        _ => false,
    }
}

/// Anonymous startup ping, same shape as authentik's `disable_startup_analytics` one.
pub async fn send_startup_analytics(product: Option<&str>) {
    if cfg!(debug_assertions)
        || cfg!(test)
        || std::env::var_os("CI").is_some()
        || env_flag("AUTHENTIK_DISABLE_STARTUP_ANALYTICS")
    {
        return;
    }
    let Ok(client) = crate::http::client_builder().build() else {
        return;
    };
    let install_id = hex::encode(Sha512::digest(
        gethostname::gethostname().to_string_lossy().as_bytes(),
    ));
    let platform = match product {
        Some(prod) => format!("{prod}:{}:{}", std::env::consts::OS, std::env::consts::ARCH),
        None => format!("{}:{}", std::env::consts::OS, std::env::consts::ARCH),
    };
    let _ = client
        .post(ANALYTICS_URL)
        .header(reqwest::header::USER_AGENT, &install_id[..16])
        .header(
            reqwest::header::HeaderName::from_static("x-authentik-product"),
            "platform",
        )
        .timeout(Duration::from_secs(5))
        .json(&serde_json::json!({
            "domain": "authentik",
            "name": "pageview",
            "referrer": ak_meta::full_version(),
            "url": format!("http://localhost/platform?&utm_medium={platform}"),
        }))
        .send()
        .await;
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.70.1", "0.70.0"));
        assert!(is_newer("0.100.0", "0.70.0"));
        assert!(!is_newer("0.70.0", "0.70.0"));
        assert!(!is_newer("0.63.3", "0.70.0"));
        assert!(!is_newer("0.70.1", "Next"));
        assert!(!is_newer("0.71.0-rc1", "0.71.0"));
    }
}

pub async fn ping_component(p: PlatformString) -> ComponentVersion {
    let channel = match grpc_endpoint(p.for_current()).await {
        Ok(c) => c,
        Err(e) => {
            return ComponentVersion {
                version: None,
                server_version: None,
                error: Some(format!("{e:?}")),
            };
        }
    };
    match PingClient::new(channel).ping(()).await {
        Ok(res) => {
            let res = res.into_inner();
            ComponentVersion {
                version: Some(res.version),
                server_version: Some(res.server_version),
                error: None,
            }
        }
        Err(e) => ComponentVersion {
            version: None,
            server_version: None,
            error: Some(format!("{e:?}")),
        },
    }
}
