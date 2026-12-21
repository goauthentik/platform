use std::{collections::HashMap, fmt::Debug};

use ak_meta::user_agent;
use ak_platform::{
    http::client_builder,
    log::{LevelFilter, set_log_level},
    paths::{DEFAULT_PROFILE, xdg_config_path},
    storage::cfgmgr::schema::Config,
};
use ak_platform_keyring::{
    self, KeyringStore as _,
    signing::{
        SigningKeyStore as _,
        hardware::{HardwareKeyStore, KeyPolicy},
        software::SoftwareSigningKey,
    },
};
use authentik_client::apis::configuration::Configuration;
use eyre::Result;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::dpop::DpopSigner;

pub mod policy;
pub mod settings;
pub use settings::{Settings, SettingsView, SshFallbackAgentConfig};

/// Hardware-backed `DPoP` keys, labelled by profile name. They sign silently:
/// every background token refresh needs a proof, so a user-presence prompt
/// would break unattended renewal.
pub fn dpop_key_store() -> Result<HardwareKeyStore> {
    Ok(HardwareKeyStore::new(
        "dpop",
        xdg_config_path("dpop-keys")?.into(),
        KeyPolicy::Silent,
    ))
}

/// The signer for a `DPoP` key: `private_key` is the PKCS#8 PEM of a software
/// key, `label` the hardware store's label (the profile name).
pub fn dpop_signer_for(
    backend: DpopKeyBackend,
    private_key: &str,
    label: &str,
) -> Result<Option<DpopSigner>> {
    match backend {
        DpopKeyBackend::None => Ok(None),
        DpopKeyBackend::Software => Ok(Some(Box::new(SoftwareSigningKey::from_pkcs8_pem(
            private_key,
        )?))),
        // Never generate here: a new key wouldn't match the bound thumbprint.
        DpopKeyBackend::Hardware => Ok(Some(dpop_key_store()?.open(label)?)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DpopKeyBackend {
    #[default]
    None,
    Software,
    Hardware,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigV1 {
    #[serde(default)]
    pub active_profile: String,
    pub profiles: HashMap<String, ConfigV1Profile>,
    #[serde(flatten)]
    pub settings: Settings,
}

impl Default for ConfigV1 {
    fn default() -> Self {
        Self {
            active_profile: DEFAULT_PROFILE.to_owned(),
            profiles: HashMap::default(),
            settings: Settings::default(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ConfigV1Profile {
    pub authentik_url: String,
    pub app_slug: String,
    pub client_id: String,
    /// From the last access token, so it can still be shown once tokens expire or are lost.
    #[serde(default)]
    pub username: String,
    /// Avatar URL from the last successful user info lookup, shown while the session can't renew.
    #[serde(default)]
    pub avatar: String,

    // Fallback if keyring isn't available
    #[serde(rename = "access_token")]
    pub fallback_access_token: String,
    #[serde(rename = "refresh_token")]
    pub fallback_refresh_token: String,
    // Empty string unless dpop_key_backend == Software.
    #[serde(rename = "dpop_private_key", default)]
    pub fallback_dpop_private_key: String,
    // Which key backend (if any) this profile's DPoP proofs are signed with.
    // Plain, non-secret — stored directly in the config JSON, not the keyring.
    #[serde(default)]
    pub dpop_key_backend: DpopKeyBackend,
    /// Set up from a sign-in to the OS with authentik (`handoff`), so renewing it also
    /// extends that OS session in ak-sysd.
    #[serde(default)]
    pub os_login: bool,

    // Not saved to JSON, loaded from keychain
    #[serde(skip)]
    access_token: String,
    #[serde(skip)]
    refresh_token: String,
    // PKCS#8 PEM; only meaningful when dpop_key_backend == Software. A
    // Hardware-backed key has no material to store here — the enclave itself
    // durably persists it, addressable again via (app_name, profile_name).
    #[serde(skip)]
    dpop_private_key: String,

    #[serde(skip)]
    http_client: Option<Client>,
}

impl Debug for ConfigV1Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigV1Profile")
            .field("authentik_url", &self.authentik_url)
            .field("app_slug", &self.app_slug)
            .field("client_id", &self.client_id)
            .field("username", &self.username)
            .field("avatar", &self.avatar)
            .field("fallback_access_token", &self.fallback_access_token.len())
            .field("fallback_refresh_token", &self.fallback_refresh_token.len())
            .field(
                "fallback_dpop_private_key",
                &self.fallback_dpop_private_key.len(),
            )
            .field("dpop_key_backend", &self.dpop_key_backend)
            .field("os_login", &self.os_login)
            .field("access_token", &self.access_token.len())
            .field("refresh_token", &self.refresh_token.len())
            .field("dpop_private_key", &self.dpop_private_key.len())
            .field("http_client", &self.http_client)
            .finish()
    }
}

impl ConfigV1Profile {
    /// Builds a fresh, non-`DPoP` profile. A key prepared by
    /// `Agent::prepare_dpop_key` is added when the profile is saved with
    /// `Agent::setup_profile`.
    pub fn from_tokens(
        authentik_url: String,
        app_slug: String,
        client_id: String,
        access_token: String,
        refresh_token: String,
    ) -> Self {
        let mut profile = Self {
            authentik_url,
            app_slug,
            client_id,
            username: String::new(),
            avatar: String::new(),
            fallback_access_token: String::new(),
            fallback_refresh_token: String::new(),
            fallback_dpop_private_key: String::new(),
            dpop_key_backend: DpopKeyBackend::None,
            os_login: false,
            access_token,
            refresh_token,
            dpop_private_key: String::new(),
            http_client: None,
        };
        profile.update_username();
        profile
    }

    pub fn access_token(&self) -> String {
        self.access_token.clone()
    }

    pub fn refresh_token(&self) -> String {
        self.refresh_token.clone()
    }

    pub fn set_access_token(&mut self, t: &str) {
        t.clone_into(&mut self.access_token);
        self.update_username();
    }

    fn update_username(&mut self) {
        // Only shown, so the unverified claims of our own token are fine.
        if let Ok(c) = crate::token::parse_unverified(&self.access_token) {
            self.username = c.preferred_username;
        }
    }

    pub fn set_refresh_token(&mut self, t: &str) {
        t.clone_into(&mut self.refresh_token);
    }

    pub fn dpop_private_key(&self) -> String {
        self.dpop_private_key.clone()
    }

    /// Sets the profile's stored `DPoP` private-key material. Only meaningful
    /// for `DpopKeyBackend::Software` — pass an empty string for `None`/`Hardware`.
    pub fn set_dpop_private_key(&mut self, t: &str) {
        t.clone_into(&mut self.dpop_private_key);
    }

    /// Whether this profile has a `DPoP` key bound to it.
    pub fn dpop_enabled(&self) -> bool {
        self.dpop_key_backend != DpopKeyBackend::None
    }

    /// The profile's `DPoP` signer, if it has one. `profile_name` is the
    /// caller's own key into `ConfigV1::profiles` (not stored redundantly on
    /// `ConfigV1Profile` itself) — for a hardware-backed profile it doubles as
    /// the enclave key label, so it must be the exact same name used when the
    /// key was created via `PrepareDpopKey`.
    pub fn dpop_signer(&self, profile_name: &str) -> Result<Option<DpopSigner>> {
        dpop_signer_for(self.dpop_key_backend, &self.dpop_private_key, profile_name)
    }

    pub fn http_client(mut self) -> Result<Client> {
        if let Some(c) = self.http_client {
            Ok(c)
        } else {
            let c = client_builder().build()?;
            self.http_client = Some(c.clone());
            Ok(c)
        }
    }

    // TEMP, the authentik-client crate currently incorrectly drops the auth for certain
    // endpoint-related endpoints, thus we inject it as a header in reqwest
    pub fn authenticated_http_client(self) -> Result<Client> {
        let c = client_builder()
            .default_headers(
                std::iter::once((
                    reqwest::header::AUTHORIZATION,
                    reqwest::header::HeaderValue::from_str(&format!(
                        "Bearer {}",
                        self.access_token()
                    ))?,
                ))
                .collect(),
            )
            .build()?;
        Ok(c)
    }

    pub fn api_config(self) -> Result<Configuration> {
        Ok(Configuration {
            base_path: format!("{}/api/v3", self.authentik_url),
            bearer_access_token: Some(self.access_token()),
            user_agent: Some(user_agent()),
            client: reqwest_middleware::ClientBuilder::new(self.authenticated_http_client()?)
                .build(),
            basic_auth: None,
            oauth_access_token: None,
            api_key: None,
        })
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Config for ConfigV1 {
    async fn post_load(&mut self) -> Result<()> {
        let settings = self.settings.effective();
        set_log_level(if settings.debug.unwrap_or(false) {
            LevelFilter::Trace
        } else {
            LevelFilter::Info
        });
        ak_meta::set_error_reporting(settings.telemetry.error_reporting.unwrap_or(true));
        let plaintext = settings
            .profile_management
            .allow_plaintext_tokens
            .unwrap_or(true);
        let fallback = |v: &String| if plaintext { v.clone() } else { String::new() };
        for (key, val) in &mut self.profiles {
            tracing::debug!(profile = key, "Getting access token for profile");
            match ak_platform_keyring::store()
                .get(
                    &ak_platform_keyring::service("access_token"),
                    key,
                    ak_platform_keyring::Accessibility::User,
                )
                .await
            {
                Ok(v) => val.set_access_token(&v),
                Err(
                    ak_platform_keyring::KeyringError::NotAvailable()
                    | ak_platform_keyring::KeyringError::NotFound(),
                ) => {
                    let t = fallback(&val.fallback_access_token);
                    val.set_access_token(&t);
                }
                Err(e) => return Err(e.into()),
            }
            tracing::debug!(profile = key, "Getting refresh token for profile");
            match ak_platform_keyring::store()
                .get(
                    &ak_platform_keyring::service("refresh_token"),
                    key,
                    ak_platform_keyring::Accessibility::User,
                )
                .await
            {
                Ok(v) => val.refresh_token = v,
                Err(
                    ak_platform_keyring::KeyringError::NotAvailable()
                    | ak_platform_keyring::KeyringError::NotFound(),
                ) => {
                    val.refresh_token = fallback(&val.fallback_refresh_token);
                }
                Err(e) => return Err(e.into()),
            }
            tracing::debug!(profile = key, "Getting DPoP private key for profile");
            match ak_platform_keyring::store()
                .get(
                    &ak_platform_keyring::service("dpop_private_key"),
                    key,
                    ak_platform_keyring::Accessibility::User,
                )
                .await
            {
                Ok(v) => val.dpop_private_key = v,
                Err(
                    ak_platform_keyring::KeyringError::NotAvailable()
                    | ak_platform_keyring::KeyringError::NotFound(),
                ) => {
                    val.dpop_private_key = fallback(&val.fallback_dpop_private_key);
                }
                Err(e) => return Err(e.into()),
            }
            // Profiles saved before `dpop_key_backend` existed only had software keys.
            if val.dpop_key_backend == DpopKeyBackend::None && !val.dpop_private_key.is_empty() {
                val.dpop_key_backend = DpopKeyBackend::Software;
            }
        }
        Ok(())
    }

    async fn pre_save(&mut self) -> Result<()> {
        let plaintext = self
            .settings
            .effective()
            .profile_management
            .allow_plaintext_tokens
            .unwrap_or(true);
        for (key, val) in &mut self.profiles {
            if !plaintext {
                val.fallback_access_token.clear();
                val.fallback_refresh_token.clear();
                val.fallback_dpop_private_key.clear();
            }
            match ak_platform_keyring::store()
                .set(
                    &ak_platform_keyring::service("access_token"),
                    key,
                    ak_platform_keyring::Accessibility::User,
                    val.access_token.clone(),
                )
                .await
            {
                Ok(()) => {}
                Err(ak_platform_keyring::KeyringError::NotAvailable()) if plaintext => {
                    val.fallback_access_token.clone_from(&val.access_token);
                }
                Err(e) => return Err(e.into()),
            }
            match ak_platform_keyring::store()
                .set(
                    &ak_platform_keyring::service("refresh_token"),
                    key,
                    ak_platform_keyring::Accessibility::User,
                    val.refresh_token.clone(),
                )
                .await
            {
                Ok(()) => {}
                Err(ak_platform_keyring::KeyringError::NotAvailable()) if plaintext => {
                    val.fallback_refresh_token.clone_from(&val.refresh_token);
                }
                Err(e) => return Err(e.into()),
            }
            if val.dpop_private_key.is_empty() {
                // No software key (none, or moved to hardware): remove any left
                // from before, rather than keeping a key nothing uses.
                val.fallback_dpop_private_key.clear();
                match ak_platform_keyring::store()
                    .delete(
                        &ak_platform_keyring::service("dpop_private_key"),
                        key,
                        ak_platform_keyring::Accessibility::User,
                    )
                    .await
                {
                    Ok(())
                    | Err(
                        ak_platform_keyring::KeyringError::NotFound()
                        | ak_platform_keyring::KeyringError::NotAvailable(),
                    ) => {}
                    Err(e) => return Err(e.into()),
                }
                continue;
            }
            match ak_platform_keyring::store()
                .set(
                    &ak_platform_keyring::service("dpop_private_key"),
                    key,
                    ak_platform_keyring::Accessibility::User,
                    val.dpop_private_key.clone(),
                )
                .await
            {
                Ok(()) => {}
                Err(ak_platform_keyring::KeyringError::NotAvailable()) if plaintext => {
                    val.fallback_dpop_private_key
                        .clone_from(&val.dpop_private_key);
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ak_platform_keyring::signing::SigningKey as _;
    use eyre::OptionExt as _;

    use super::*;
    use crate::dpop::{build_proof, thumbprint};

    /// A profile saved before `dpop_key_backend` existed: the software key in
    /// the plaintext fallback, and no backend field.
    #[tokio::test]
    async fn software_dpop_profile_from_before_backends_still_signs() -> Result<()> {
        let key = SoftwareSigningKey::generate();
        let mut cfg: ConfigV1 = serde_json::from_value(serde_json::json!({
            "profiles": {
                "dpop-before-backends": {
                    "authentik_url": "https://authentik.example",
                    "app_slug": "app",
                    "client_id": "client",
                    "access_token": "",
                    "refresh_token": "",
                    "dpop_private_key": key.to_pkcs8_pem()?,
                }
            }
        }))?;
        cfg.post_load().await?;

        let p = cfg
            .profiles
            .get("dpop-before-backends")
            .ok_or_eyre("profile missing")?;
        assert_eq!(p.dpop_key_backend, DpopKeyBackend::Software);
        let signer = p
            .dpop_signer("dpop-before-backends")?
            .ok_or_eyre("profile has no DPoP key")?;
        assert_eq!(signer.backend(), key.backend());
        assert_eq!(thumbprint(signer.as_ref())?, thumbprint(&key)?);
        build_proof(
            signer.as_ref(),
            "POST",
            "https://authentik.example/t/",
            None,
        )?;
        Ok(())
    }

    #[tokio::test]
    async fn moving_to_hardware_deletes_software_key() -> Result<()> {
        const NAME: &str = "dpop-moved-to-hardware";
        let service = ak_platform_keyring::service("dpop_private_key");
        let stored = async || {
            ak_platform_keyring::store()
                .get(&service, NAME, ak_platform_keyring::Accessibility::User)
                .await
        };

        let mut p = ConfigV1Profile::from_tokens(
            "https://authentik.example".to_owned(),
            "app".to_owned(),
            "client".to_owned(),
            String::new(),
            String::new(),
        );
        p.dpop_key_backend = DpopKeyBackend::Software;
        p.set_dpop_private_key(&SoftwareSigningKey::generate().to_pkcs8_pem()?);
        // As if the keyring had been unavailable when it was first saved.
        p.fallback_dpop_private_key = p.dpop_private_key();
        let mut cfg = ConfigV1::default();
        cfg.profiles.insert(NAME.to_owned(), p);
        cfg.pre_save().await?;
        assert!(stored().await.is_ok());

        // What `Agent::setup_profile` does for a login with a hardware key.
        let p = cfg.profiles.get_mut(NAME).ok_or_eyre("profile missing")?;
        p.dpop_key_backend = DpopKeyBackend::Hardware;
        p.set_dpop_private_key("");
        cfg.pre_save().await?;

        assert!(matches!(
            stored().await,
            Err(ak_platform_keyring::KeyringError::NotFound())
        ));
        let p = cfg.profiles.get(NAME).ok_or_eyre("profile missing")?;
        assert!(p.fallback_dpop_private_key.is_empty());
        Ok(())
    }
}
