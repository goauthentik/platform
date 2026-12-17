use std::{collections::HashMap, fmt::Debug};

use ak_meta::user_agent;
use ak_platform::{
    dpop::DpopKeyPair,
    http::client_builder,
    log::{LevelFilter, set_log_level},
    paths::DEFAULT_PROFILE,
    storage::cfgmgr::schema::Config,
};
use ak_platform_keyring::{self, KeyringStore as _};
use authentik_client::apis::configuration::Configuration;
use eyre::Result;
use reqwest::Client;
use serde::{Deserialize, Serialize};

pub mod policy;
pub mod settings;
pub use settings::{Settings, SettingsView, SshFallbackAgentConfig};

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
    // Empty string if this profile is not DPoP key-bound.
    #[serde(rename = "dpop_private_key", default)]
    pub fallback_dpop_private_key: String,

    // Not saved to JSON, loaded from keychain
    #[serde(skip)]
    access_token: String,
    #[serde(skip)]
    refresh_token: String,
    // PKCS#8 PEM; empty string if this profile is not DPoP key-bound.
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
            .field("access_token", &self.access_token.len())
            .field("refresh_token", &self.refresh_token.len())
            .field("dpop_private_key", &self.dpop_private_key.len())
            .field("http_client", &self.http_client)
            .finish()
    }
}

impl ConfigV1Profile {
    pub fn from_tokens(
        authentik_url: String,
        app_slug: String,
        client_id: String,
        access_token: String,
        refresh_token: String,
        dpop_private_key: String,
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
            access_token,
            refresh_token,
            dpop_private_key,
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

    /// Whether this profile has a `DPoP` keypair bound to it.
    pub fn dpop_enabled(&self) -> bool {
        !self.dpop_private_key.is_empty()
    }

    /// The profile's `DPoP` keypair, if it has one.
    pub fn dpop_keypair(&self) -> Result<Option<DpopKeyPair>> {
        if self.dpop_private_key.is_empty() {
            return Ok(None);
        }
        Ok(Some(DpopKeyPair::from_pkcs8_pem(&self.dpop_private_key)?))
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
