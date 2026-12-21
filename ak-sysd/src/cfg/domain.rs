use std::{
    str::FromStr as _,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use ak_meta::user_agent;
use ak_platform::{generated::sys_ctrl::Domain, http::client_builder};
use ak_platform_keyring::KeyringStore as _;
use authentik_client::{
    apis::configuration::Configuration,
    models::{AgentConfig, CurrentBrand, EnrollRequest},
};
use eyre::{Context as _, Result, bail, eyre};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, RwLock};

use crate::state::StateStore;

/// Domain tokens are stored in the keyring under this service name, scoped
/// per-domain via the `user` field (the domain name).
fn keyring_service() -> String {
    ak_platform_keyring::service("sysd-domain-token")
}

#[derive(Debug, Serialize, Deserialize, Clone, Default)]
pub struct DomainConfig {
    pub enabled: bool,
    pub authentik_url: String,
    pub domain: String,
    pub managed: bool,
    /// Only present in the JSON file if the keyring is unavailable.
    #[serde(rename = "token", default)]
    pub fallback_token: String,
    #[serde(skip)]
    pub token: String,
    /// Set when the keyring entry was found but is permanently unreadable and
    /// has been discarded — the domain needs a fresh enrollment, not a retry.
    #[serde(skip)]
    pub needs_reenroll: bool,
}

impl DomainConfig {
    fn file_name(&self) -> String {
        format!("{}.json", self.domain)
    }
}

#[derive(Debug)]
pub struct LoadedDomain {
    pub cfg: DomainConfig,
    pub api: Configuration,
    pub remote: Arc<RwLock<Option<AgentConfig>>>,
    // Supplies the flow_authentication slug used by interactive auth.
    pub brand: Arc<RwLock<Option<CurrentBrand>>>,
    /// Result of the last healthcheck (`fetch_remote_config`); false until one succeeds.
    pub healthy: Arc<AtomicBool>,
}

impl From<&LoadedDomain> for Domain {
    fn from(d: &LoadedDomain) -> Self {
        Self {
            name: d.cfg.domain.clone(),
            url: d.cfg.authentik_url.clone(),
            managed: d.cfg.managed,
            healthy: Some(d.healthy.load(Ordering::Relaxed)),
        }
    }
}

#[derive(Clone, Copy)]
enum TokenFormat {
    Bearer,
    BearerAgent,
}

fn build_api_client(
    authentik_url: &str,
    token: &str,
    format: TokenFormat,
) -> Result<Configuration> {
    let header_value = match format {
        TokenFormat::Bearer => format!("Bearer {token}"),
        TokenFormat::BearerAgent => format!("Bearer+agent {token}"),
    };
    Ok(Configuration {
        base_path: format!("{}/api/v3", authentik_url.trim_end_matches('/')),
        bearer_access_token: None,
        user_agent: Some(user_agent()),
        client: reqwest_middleware::ClientBuilder::new(
            client_builder()
                .default_headers(
                    [
                        (
                            reqwest::header::AUTHORIZATION,
                            reqwest::header::HeaderValue::from_str(&header_value)?,
                        ),
                        (
                            reqwest::header::HeaderName::from_str("X-AK-Platform-Version")?,
                            reqwest::header::HeaderValue::from_str(&ak_meta::version())?,
                        ),
                    ]
                    .into_iter()
                    .collect(),
                )
                .build()?,
        )
        .build(),
        ..Default::default()
    })
}

/// An API client for `authentik_url` that authenticates as a user's `access_token`
/// rather than as this device.
#[cfg(any(target_os = "linux", windows, test))]
pub(crate) fn user_api_client(authentik_url: &str, access_token: &str) -> Result<Configuration> {
    build_api_client(authentik_url, access_token, TokenFormat::Bearer)
}

/// Rejects domain names that would let a saved/deleted file escape
/// `domain_dir` (e.g. via `..` or path separators) before it's ever joined
/// into a path — ported from Go's `ensurePathWithinDir` guard.
fn validate_domain_name(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        bail!("invalid domain name: {name}");
    }
    Ok(())
}

#[derive(Debug)]
pub struct DomainManager {
    domain_dir: String,
    state: Arc<StateStore>,
    domains: RwLock<Vec<Arc<LoadedDomain>>>,
    /// Serializes managed (re-)enrolment: each enrolment revokes the previous
    /// device token, so two running at once leave one side with a dead token.
    managed_lock: Mutex<()>,
}

impl DomainManager {
    pub async fn new(domain_dir: String, state: Arc<StateStore>) -> Result<Arc<Self>> {
        let dm = Arc::new(Self {
            domain_dir,
            state,
            domains: RwLock::new(Vec::new()),
            managed_lock: Mutex::new(()),
        });
        dm.load_all().await?;
        Ok(dm)
    }

    /// Loads every `*.json` file in `domain_dir`, pulling each domain's token
    /// from the keyring (falling back to the in-file token if the keyring
    /// entry is missing), then loads any MDM-managed domain on top.
    pub async fn load_all(&self) -> Result<()> {
        tracing::info!("Loading domains...");
        let mut loaded = Vec::new();

        if !self.domain_dir.is_empty() {
            let _ = std::fs::create_dir_all(&self.domain_dir);
            let entries = std::fs::read_dir(&self.domain_dir)
                .map_err(|e| eyre!("failed to read domain_dir {}: {e}", self.domain_dir))?;
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let raw = std::fs::read_to_string(&path)?;
                let mut cfg: DomainConfig = serde_json::from_str(&raw)?;
                self.resolve_token(&mut cfg).await;

                // Pre-seed from the on-disk cache so components have a
                // last-known-good AgentConfig/brand before healthcheck_all's
                // network round-trip completes (offline/degraded-network
                // resilience, mirroring Go's bbolt-backed cache).
                let (remote, brand) = match self.state.domain_cache_get(&cfg.domain).await {
                    Ok(Some((cfg_json, brand_json, _))) => (
                        serde_json::from_str(&cfg_json).ok(),
                        serde_json::from_str(&brand_json).ok(),
                    ),
                    Ok(None) => (None, None),
                    Err(e) => {
                        tracing::warn!(
                            domain = %cfg.domain,
                            "failed to load cached domain config: {e:?}"
                        );
                        (None, None)
                    }
                };

                loaded.push(Arc::new(LoadedDomain {
                    api: build_api_client(
                        &cfg.authentik_url,
                        &cfg.token,
                        TokenFormat::BearerAgent,
                    )?,
                    remote: Arc::new(RwLock::new(remote)),
                    brand: Arc::new(RwLock::new(brand)),
                    healthy: Arc::default(),
                    cfg,
                }));
            }
        }

        tracing::info!("Loaded {} domains", loaded.len());
        *self.domains.write().await = loaded;

        if let Err(e) = self.load_managed(false).await {
            tracing::warn!("failed to load managed domain config: {e:?}");
        }
        Ok(())
    }

    /// Fills in `cfg.token` from the keyring, falling back to the on-disk copy.
    ///
    /// `NotAccessible` (macOS errSecInteractionNotAllowed) is the one failure
    /// that never resolves by retrying: the item exists but this process can
    /// never read it. Delete it and flag the domain for re-enrollment so the
    /// next load replaces it, instead of retrying forever on every access.
    async fn resolve_token(&self, cfg: &mut DomainConfig) {
        cfg.token = match ak_platform_keyring::store()
            .get(
                &keyring_service(),
                &cfg.domain,
                ak_platform_keyring::Accessibility::Always,
            )
            .await
        {
            Ok(token) if !token.is_empty() => token,
            Ok(_) => {
                tracing::warn!(
                    domain = cfg.domain,
                    "keyring returned an empty domain token, falling back to file"
                );
                cfg.fallback_token.clone()
            }
            Err(ak_platform_keyring::KeyringError::NotAccessible()) => {
                tracing::warn!(
                    domain = cfg.domain,
                    "domain token is not readable by this process, discarding it"
                );
                if let Err(e) = ak_platform_keyring::store()
                    .delete(
                        &keyring_service(),
                        &cfg.domain,
                        ak_platform_keyring::Accessibility::Always,
                    )
                    .await
                {
                    tracing::warn!(
                        domain = cfg.domain,
                        "failed to delete unreadable domain token: {e:?}"
                    );
                }
                cfg.needs_reenroll = cfg.fallback_token.is_empty();
                cfg.fallback_token.clone()
            }
            Err(e) => {
                tracing::warn!(
                    domain = cfg.domain,
                    "failed load domain token from keyring, falling back to file: {e:?}"
                );
                cfg.fallback_token.clone()
            }
        };
    }

    /// Re-reads the keyring for any domain that came up token-less.
    ///
    /// `save_domain` blanks the on-disk `fallback_token` once the keyring
    /// write succeeds, so a keyring *read* failure at load time leaves an
    /// empty token behind — and `load_all` only re-runs when a domain is
    /// added or removed. ak-sysd starting before the keychain/secret service
    /// is readable is normal boot ordering, not an edge case, and the result
    /// was every request for that domain going out with a bare
    /// `Authorization: Bearer+agent ` (and JWTs signed with an empty secret)
    /// for the rest of the process lifetime. Retrying on access repairs the
    /// domain on first use after unlock.
    async fn repair_tokens(&self) {
        let mut domains = self.domains.write().await;
        for d in domains.iter_mut() {
            if !d.cfg.token.is_empty() {
                continue;
            }
            let mut cfg = d.cfg.clone();
            self.resolve_token(&mut cfg).await;
            if cfg.token.is_empty() {
                tracing::warn!(domain = cfg.domain, "domain has no usable token");
                continue;
            }
            match build_api_client(&cfg.authentik_url, &cfg.token, TokenFormat::BearerAgent) {
                Ok(api) => {
                    tracing::info!(domain = cfg.domain, "recovered domain token from keyring");
                    let repaired = Arc::new(LoadedDomain {
                        api,
                        remote: Arc::clone(&d.remote),
                        brand: Arc::clone(&d.brand),
                        healthy: Arc::clone(&d.healthy),
                        cfg,
                    });
                    *d = repaired;
                }
                Err(e) => {
                    tracing::warn!(domain = cfg.domain, "failed to rebuild API client: {e:?}");
                }
            }
        }
    }

    pub async fn domains(&self) -> Vec<Arc<LoadedDomain>> {
        let needs_repair = self
            .domains
            .read()
            .await
            .iter()
            .any(|d| d.cfg.token.is_empty());
        if needs_repair {
            self.repair_tokens().await;
        }
        self.domains.read().await.clone()
    }

    pub async fn min_refresh_interval(&self) -> Option<u64> {
        // Smallest refresh_interval (seconds) across domains that have a
        // loaded remote config; fall back to the default when none is available.
        let mut refresh_interval: Option<u64> = None;
        for d in self.domains().await {
            if let Some(remote) = d.remote.read().await.as_ref()
                && let Ok(secs) = u64::try_from(remote.refresh_interval)
                && secs > 0
            {
                refresh_interval = Some(refresh_interval.map_or(secs, |m| m.min(secs)));
            }
        }
        refresh_interval
    }

    /// First enabled domain — mirrors Go's `dom[0]` shortcut for
    /// single-tenant components (ping, auth, directory, device). Do not
    /// invent smarter "current domain" selection here.
    ///
    /// Token-less domains are skipped rather than handed out: every caller
    /// either signs with the token or sends it as the bearer credential, so
    /// returning one produces unauthenticated requests instead of an error.
    ///
    /// An MDM-managed domain wins over a user-enrolled one: it carries the
    /// connector the organization assigned, and which of the two comes first
    /// otherwise depends on file order.
    pub async fn active(&self) -> Result<Arc<LoadedDomain>> {
        let domains = self.domains().await;
        let usable = |d: &&Arc<LoadedDomain>| d.cfg.enabled && !d.cfg.token.is_empty();
        let selected = domains
            .iter()
            .find(|d| usable(d) && d.cfg.managed)
            .or_else(|| domains.iter().find(usable))
            .cloned()
            .ok_or_else(|| eyre!("no enabled domain configured"))?;
        tracing::debug!(
            domain = %selected.cfg.domain,
            managed = selected.cfg.managed,
            "selected active domain"
        );
        Ok(selected)
    }

    pub async fn save_domain(&self, cfg: DomainConfig) -> Result<()> {
        validate_domain_name(&cfg.domain)?;
        let mut on_disk = cfg.clone();

        match ak_platform_keyring::store()
            .set(
                &keyring_service(),
                &cfg.domain,
                ak_platform_keyring::Accessibility::Always,
                cfg.token.clone(),
            )
            .await
        {
            Ok(()) => on_disk.fallback_token = String::new(),
            Err(e) => {
                on_disk.fallback_token = cfg.token.clone();
                tracing::warn!(
                    "failed to save domain token to keyring, falling back to file: {e:?}"
                );
            }
        }

        let path = std::path::Path::new(&self.domain_dir).join(cfg.file_name());
        std::fs::create_dir_all(&self.domain_dir)?;

        let json = serde_json::to_string_pretty(&on_disk)?;
        std::fs::write(&path, json)?;

        let loaded = Arc::new(LoadedDomain {
            api: build_api_client(&cfg.authentik_url, &cfg.token, TokenFormat::BearerAgent)?,
            remote: Arc::new(RwLock::new(None)),
            brand: Arc::new(RwLock::new(None)),
            healthy: Arc::default(),
            cfg,
        });
        let mut domains = self.domains.write().await;
        domains.retain(|d| d.cfg.domain != loaded.cfg.domain);
        domains.push(loaded);
        Ok(())
    }

    pub async fn delete_domain(&self, name: &str) -> Result<()> {
        validate_domain_name(name)?;
        let path = std::path::Path::new(&self.domain_dir).join(format!("{name}.json"));
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        if let Err(e) = ak_platform_keyring::store()
            .delete(
                &keyring_service(),
                name,
                ak_platform_keyring::Accessibility::Always,
            )
            .await
        {
            tracing::warn!("failed to delete domain token from keyring: {e:?}");
        }
        self.domains.write().await.retain(|d| d.cfg.domain != name);
        Ok(())
    }

    /// Exchanges a one-time registration token for a permanent device token.
    /// Does not save the resulting domain — callers must call
    /// `save_domain` explicitly, mirroring Go's `Enroll()`/`SaveDomain()` split.
    pub async fn enroll(
        &self,
        domain: String,
        authentik_url: String,
        one_time_token: String,
    ) -> Result<DomainConfig> {
        let serial = ak_platform_facts::serial().context("failed to get serial")?;
        let hostname = ak_platform_facts::hostname();
        let api = build_api_client(&authentik_url, &one_time_token, TokenFormat::Bearer)
            .context("failed to get API client")?;
        let res = authentik_client::apis::endpoints_api::endpoints_agents_connectors_enroll_create(
            &api,
            EnrollRequest::new(serial, hostname),
        )
        .await
        .map_err(|e| eyre!("enrollment failed: {e}"))?;

        Ok(DomainConfig {
            enabled: true,
            authentik_url,
            domain,
            managed: false,
            fallback_token: String::new(),
            token: res.token,
            needs_reenroll: false,
        })
    }

    /// Verifies connectivity for a domain, mirroring Go's `Test()`.
    pub async fn test(&self, cfg: &DomainConfig) -> Result<AgentConfig> {
        let api = build_api_client(&cfg.authentik_url, &cfg.token, TokenFormat::BearerAgent)?;
        let remote = authentik_client::apis::endpoints_api::endpoints_agents_connectors_agent_config_retrieve(&api)
            .await
            .map_err(|e| eyre!("connectivity test failed: {e}"))?;
        Ok(remote)
    }

    /// Tests every loaded domain, refreshing `remote`/`brand` and persisting
    /// to the on-disk `domain_cache`; any that fail are logged and left
    /// enabled (mirroring the lack of hard-disable behavior actually
    /// verified in this pass — flagged for confirmation against
    /// `SystemAgent.DomainCheck()`).
    pub async fn healthcheck_all(&self) {
        let domains = self.domains().await;
        for d in domains {
            if let Err(e) = self.fetch_remote_config(&d.cfg.domain).await {
                tracing::warn!(domain = d.cfg.domain, "domain healthcheck failed: {e:?}");
            }
        }
    }

    /// Refreshes a domain's cached `AgentConfig`, writing it into the
    /// `domain_cache` state table alongside the in-memory copy.
    pub async fn fetch_remote_config(&self, domain_name: &str) -> Result<()> {
        let domains = self.domains().await;
        let Some(d) = domains.iter().find(|d| d.cfg.domain == domain_name) else {
            bail!("domain not found: {domain_name}");
        };
        let res = self.refresh_remote_config(d).await;
        d.healthy.store(res.is_ok(), Ordering::Relaxed);
        res
    }

    async fn refresh_remote_config(&self, d: &LoadedDomain) -> Result<()> {
        let domain_name = d.cfg.domain.as_str();
        let remote = self.test(&d.cfg).await?;
        let cfg_json = serde_json::to_string(&remote)?;

        let brand = authentik_client::apis::core_api::core_brands_current_retrieve(&d.api)
            .await
            .map_err(|e| eyre!("failed to fetch current brand: {e}"))?;
        let brand_json = serde_json::to_string(&brand)?;

        self.state
            .domain_cache_set(
                domain_name,
                &cfg_json,
                &brand_json,
                chrono::Utc::now().timestamp(),
            )
            .await
            .context("failed to persist domain cache")?;
        *d.remote.write().await = Some(remote);
        *d.brand.write().await = Some(brand);
        Ok(())
    }

    /// Loads (or re-enrolls, or removes) the MDM-managed domain. See
    /// `cfg::managed` for the platform-specific config source. `force` re-enrolls
    /// even if the existing domain looks fine, e.g. after the server revoked its token.
    pub async fn load_managed(&self, force: bool) -> Result<()> {
        const MANAGED_DOMAIN_NAME: &str = "ak-mdm-managed";
        let _guard = self.managed_lock.lock().await;

        let Some(managed) = crate::cfg::managed::load_managed_config()? else {
            // The managed config is gone, so a managed domain left on disk is
            // stale: nothing refreshes it and it would still be picked as the
            // active domain.
            if self
                .domains()
                .await
                .iter()
                .any(|d| d.cfg.domain == MANAGED_DOMAIN_NAME)
            {
                tracing::info!("managed config absent, removing managed domain");
                self.delete_domain(MANAGED_DOMAIN_NAME).await?;
            }
            return Ok(());
        };
        let existing = self
            .domains()
            .await
            .into_iter()
            .find(|d| d.cfg.domain == MANAGED_DOMAIN_NAME);

        if let Some(existing) = &existing
            && !force
            && existing
                .cfg
                .authentik_url
                .eq_ignore_ascii_case(&managed.url)
            && !existing.cfg.needs_reenroll
        {
            tracing::debug!("resumed existing managed domain");
            return Ok(());
        }

        // Enroll before dropping the old domain so a failed enrollment (e.g. an
        // expired registration token) doesn't leave the device with no domain.
        let mut cfg = self
            .enroll(
                MANAGED_DOMAIN_NAME.to_owned(),
                managed.url,
                managed.registration_token,
            )
            .await
            .map_err(|e| eyre!("failed to enroll managed domain: {e}"))?;
        cfg.managed = true;
        // The MDM config points somewhere else now, the token was discarded as
        // unreadable, or the server revoked it — clear out the old one.
        if existing.is_some()
            && let Err(e) = self.delete_domain(MANAGED_DOMAIN_NAME).await
        {
            tracing::warn!("failed to delete old managed domain: {e:?}");
        }
        self.save_domain(cfg).await?;
        Ok(())
    }
}

#[cfg(any(test, debug_assertions))]
#[expect(clippy::unwrap_used, reason = "test helpers")]
pub mod testutils {
    use std::sync::Arc;

    use tempfile::TempDir;

    use crate::{cfg::domain::DomainManager, state::StateStore};

    pub async fn test_manager(state: Arc<StateStore>) -> Arc<DomainManager> {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("ak-sysd-domains");
        DomainManager::new(path.to_str().unwrap().to_owned(), state)
            .await
            .unwrap()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use authentik_client::models::{AgentConfig, CurrentBrand};
    use tempfile::TempDir;

    use super::*;
    use crate::state::testutils::test_store;

    /// Regression test for the domain_cache write/read round trip: a value
    /// written via `domain_cache_set` must come back out through
    /// `domain_cache_get` and pre-seed `LoadedDomain.remote`/`.brand` on the
    /// next `load_all`, without ever touching the network.
    #[tokio::test]
    async fn load_all_pre_seeds_remote_and_brand_from_domain_cache() {
        let state = Arc::new(test_store());
        let dir = TempDir::new().unwrap();

        let cfg = DomainConfig {
            enabled: true,
            authentik_url: "https://authentik.example".to_string(),
            domain: "cached-domain".to_string(),
            managed: false,
            fallback_token: "atoken".to_string(),
            token: String::new(),
            needs_reenroll: false,
        };
        std::fs::write(
            dir.path().join(cfg.file_name()),
            serde_json::to_string(&cfg).unwrap(),
        )
        .unwrap();

        let remote = AgentConfig {
            device_id: "device-123".to_string(),
            ..Default::default()
        };
        let brand = CurrentBrand {
            flow_authentication: Some("default-authentication-flow".to_string()),
            ..Default::default()
        };

        state
            .domain_cache_set(
                &cfg.domain,
                &serde_json::to_string(&remote).unwrap(),
                &serde_json::to_string(&brand).unwrap(),
                1234,
            )
            .await
            .unwrap();

        let manager = DomainManager::new(dir.path().to_str().unwrap().to_string(), state)
            .await
            .unwrap();

        let domains = manager.domains().await;
        let loaded = domains
            .iter()
            .find(|d| d.cfg.domain == "cached-domain")
            .expect("domain should be loaded");

        let loaded_remote = loaded
            .remote
            .read()
            .await
            .clone()
            .expect("remote should be pre-seeded from cache");
        assert_eq!(loaded_remote.device_id, "device-123");

        let loaded_brand = loaded
            .brand
            .read()
            .await
            .clone()
            .expect("brand should be pre-seeded from cache");
        assert_eq!(
            loaded_brand.flow_authentication,
            Some("default-authentication-flow".to_string())
        );
    }

    /// With a user-enrolled and an MDM-managed domain both usable, the managed
    /// one is selected whatever order the files are read in.
    #[tokio::test]
    async fn active_prefers_managed_domain() {
        let state = Arc::new(test_store());
        let dir = TempDir::new().unwrap();

        for (domain, managed) in [("a-user", false), ("b-managed", true), ("c-user", false)] {
            let cfg = DomainConfig {
                enabled: true,
                authentik_url: "https://authentik.example".to_string(),
                domain: domain.to_string(),
                managed,
                fallback_token: "atoken".to_string(),
                token: String::new(),
                needs_reenroll: false,
            };
            std::fs::write(
                dir.path().join(cfg.file_name()),
                serde_json::to_string(&cfg).unwrap(),
            )
            .unwrap();
        }

        let manager = DomainManager::new(dir.path().to_str().unwrap().to_string(), state)
            .await
            .unwrap();

        assert_eq!(manager.active().await.unwrap().cfg.domain, "b-managed");
    }

    /// A domain whose token was unreadable at load time (keyring down, and
    /// `save_domain` already blanked the on-disk fallback) must never be
    /// handed to a caller that would then send requests with no credential —
    /// and must recover once the keyring answers again.
    #[tokio::test]
    async fn token_less_domain_is_withheld_then_repaired() {
        let state = Arc::new(test_store());
        let dir = TempDir::new().unwrap();

        let cfg = DomainConfig {
            enabled: true,
            authentik_url: "https://authentik.example".to_string(),
            domain: "tokenless".to_string(),
            managed: false,
            fallback_token: String::new(),
            token: String::new(),
            needs_reenroll: false,
        };
        std::fs::write(
            dir.path().join(cfg.file_name()),
            serde_json::to_string(&cfg).unwrap(),
        )
        .unwrap();

        let manager = DomainManager::new(dir.path().to_str().unwrap().to_string(), state)
            .await
            .unwrap();

        assert!(
            manager.active().await.is_err(),
            "a token-less domain must not be served as active"
        );

        ak_platform_keyring::store()
            .set(
                &keyring_service(),
                &cfg.domain,
                ak_platform_keyring::Accessibility::Always,
                "recovered-token".to_string(),
            )
            .await
            .unwrap();

        let active = manager
            .active()
            .await
            .expect("domain should recover once the keyring answers");
        assert_eq!(active.cfg.token, "recovered-token");
    }
}
