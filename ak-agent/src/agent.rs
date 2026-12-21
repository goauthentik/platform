use std::{collections::HashMap, sync::Arc};

use ak_platform::{
    events::EventBus,
    generated::agent_ctrl::{Profile, ProfileStatus},
    paths::xdg_config_path,
    setup,
    storage::cfgmgr::ConfigManager,
    string::PlatformString,
};
use ak_platform_authz::{
    Caller, Operation, PromptAccount,
    sys::{self, AuthorizationRequest},
};
use ak_platform_keyring::signing::{
    KeyBackend, SigningKeyError, SigningKeyStore as _, software::SoftwareSigningKey,
};
use authentik_client::{apis::core_api::core_users_me_retrieve, models::SessionUser};
use eyre::{OptionExt as _, Result, WrapErr as _, bail, eyre};
use url::Url;
use waitgroup::WaitGroup;

use crate::{
    config::{
        ConfigV1, ConfigV1Profile, DpopKeyBackend, Settings, SettingsView, dpop_key_store,
        dpop_signer_for,
    },
    dpop::{DpopSigner, LocalDpopProver, thumbprint},
    grpc::AgentGRPCServer,
    ssh::AgentSSHServer,
    token::global::GlobalTokenManager,
};

#[derive(serde::Serialize)]
pub struct ProfileView {
    #[serde(flatten)]
    pub profile: Profile,
    /// Cached, so it's still shown when the session can't renew.
    pub avatar: String,
}

#[derive(Clone)]
pub struct Agent {
    pub cfg: Arc<ConfigManager<ConfigV1>>,
    pub gtm: Arc<GlobalTokenManager>,
    pub bus: EventBus,
    /// `DPoP` keys of logins in progress, by profile name.
    pub pending_dpop: PendingDpopKeys,
}

/// `DPoP` keys of logins in progress. Kept out of the config until the login
/// is saved, so a profile keeps its current key (and the tokens bound to it)
/// if the login fails or is cancelled.
pub type PendingDpopKeys = Arc<tokio::sync::Mutex<HashMap<String, PendingDpopKey>>>;

/// Gives `profile` the key its login prepared, if the server bound the tokens
/// to it. An unbound login drops the key; the profile then has none.
fn apply_pending_dpop(
    profile: &mut ConfigV1Profile,
    pending: Option<PendingDpopKey>,
    dpop_bound: bool,
    name: &str,
) -> Result<()> {
    if dpop_bound {
        let pending = pending.ok_or_else(|| eyre!("no DPoP key prepared for profile '{name}'"))?;
        profile.dpop_key_backend = pending.backend;
        profile.set_dpop_private_key(&pending.private_key);
    }
    Ok(())
}

pub struct PendingDpopKey {
    backend: DpopKeyBackend,
    /// PKCS#8 PEM of a software key; empty for hardware keys, which the store holds.
    private_key: String,
    app_slug: String,
}

impl Agent {
    pub async fn new() -> Result<Self> {
        Settings::check_policy()?;
        let cfg = ConfigManager::new(xdg_config_path("config.json")?).await?;
        let bus = EventBus::new();
        Ok(Self {
            gtm: Arc::new(GlobalTokenManager::new(Arc::clone(&cfg), bus.clone()).await?),
            cfg,
            bus,
            pending_dpop: PendingDpopKeys::default(),
        })
    }

    pub async fn settings(&self) -> Settings {
        self.cfg.read().await.settings.effective()
    }

    pub async fn settings_view(&self) -> SettingsView {
        let user = self.cfg.read().await.settings.clone();
        SettingsView {
            effective: user.effective(),
            policy: Settings::policy().clone(),
            user,
        }
    }

    /// Replaces the user's settings. The policy still applies on top of them.
    pub async fn set_settings(&self, settings: Settings) -> Result<()> {
        self.cfg.write().await.settings = settings;
        self.cfg.save().await
    }

    /// Shows the authorization prompt as configured, without granting anything. True if approved.
    pub async fn test_prompt(&self) -> Result<bool> {
        let settings = self.settings().await;
        let active = self.cfg.read().await.active_profile.clone();
        let account = self.prompt_account(&active).await;
        // This process is the caller, so the prompt shows it like any other.
        let caller = tokio::task::spawn_blocking(|| Caller::from_pid(std::process::id())).await?;
        sys::prompt(AuthorizationRequest {
            // Reads as "authentik Agent wants to read your authentik account info".
            operation: Operation::WhoAmI,
            msg: PlatformString::new_with_default("show a test authorization prompt"),
            caller,
            target: String::new(),
            account,
            custom_prompt: settings.experimental.custom_prompt.unwrap_or(false),
            details: Vec::new(),
            note: None,
        })
        .await
    }

    /// Signs in to authentik with the device flow and saves the result as profile `name`.
    /// `on_url` gets the URL the user has to open.
    pub async fn login<C: FnOnce(Url) -> Result<()>>(
        &self,
        name: &str,
        authentik_url: String,
        client_id: String,
        app_slug: String,
        on_url: C,
    ) -> Result<()> {
        // Checked again when saving; this only spares a login that can't be saved.
        let rules = self.settings().await.profile_management;
        rules.check_url(&authentik_url)?;
        let (signer, _) = self
            .prepare_dpop_key(name, authentik_url.clone(), app_slug.clone())
            .await
            .wrap_err("failed to prepare DPoP key")?;
        let prof = setup::setup(
            setup::Options {
                authentik_url: Url::parse(&authentik_url).wrap_err("invalid authentik URL")?,
                app_slug: app_slug.clone(),
                client_id: client_id.clone(),
                user_agent: ak_meta::user_agent(),
                require_dpop: rules.require_dpop.unwrap_or(false),
            },
            setup::DpopKey {
                jkt: thumbprint(signer.as_ref())?,
                prover: &LocalDpopProver(signer.as_ref()),
            },
            on_url,
        )
        .await
        .wrap_err("device flow setup failed")?;
        let (Some(at), Some(rt)) = (prof.access_token, prof.refresh_token) else {
            bail!("device flow setup did not return access/refresh token");
        };
        self.setup_profile(
            name,
            ConfigV1Profile::from_tokens(authentik_url, app_slug, client_id, at, rt),
            prof.dpop_bound,
        )
        .await
        .wrap_err("failed to save profile")
    }

    /// [`Self::login`] again with an existing profile's settings, e.g. after its refresh token
    /// expired.
    pub async fn reauth<C: FnOnce(Url) -> Result<()>>(&self, name: &str, on_url: C) -> Result<()> {
        let prof = self.profile(name).await?;
        self.login(
            name,
            prof.authentik_url,
            prof.client_id,
            prof.app_slug,
            on_url,
        )
        .await
    }

    /// The signed-in user of `name`. Caches their avatar, so it's still shown when the session
    /// can't renew.
    pub async fn user_info(&self, name: &str) -> Result<SessionUser> {
        let prof = self.profile(name).await?;
        let cached_avatar = prof.avatar.clone();
        let me = core_users_me_retrieve(&prof.api_config()?).await?;
        if cached_avatar != me.user.avatar {
            if let Some(p) = self.cfg.write().await.profiles.get_mut(name) {
                p.avatar.clone_from(&me.user.avatar);
            }
            if let Err(e) = self.cfg.save().await {
                tracing::warn!(profile = name, "failed to cache avatar: {e:?}");
            }
        }
        Ok(me)
    }

    async fn profile(&self, name: &str) -> Result<ConfigV1Profile> {
        self.cfg
            .read()
            .await
            .profiles
            .get(name)
            .cloned()
            .ok_or_eyre("profile not found")
    }

    /// The account of `profile`, as authorization prompts show it.
    pub async fn prompt_account(&self, profile: &str) -> Option<PromptAccount> {
        let cfg = self.cfg.read().await;
        let p = cfg.profiles.get(profile)?;
        Some(PromptAccount {
            profile: profile.to_owned(),
            username: p.username.clone(),
            authentik_url: p.authentik_url.clone(),
        })
    }

    /// Establish (generating if needed) the `DPoP` key for a login of profile
    /// `name` before the device flow starts, since its thumbprint must ride the
    /// initial device-authorization request. The key is only stored with the
    /// profile by [`Self::setup_profile`]. Returns the signer and whether it is
    /// hardware-backed.
    pub async fn prepare_dpop_key(
        &self,
        name: &str,
        authentik_url: String,
        app_slug: String,
    ) -> Result<(DpopSigner, bool)> {
        let software = || -> Result<(DpopSigner, String)> {
            let key = SoftwareSigningKey::generate();
            let pem = key.to_pkcs8_pem()?;
            Ok((Box::new(key), pem))
        };
        let (signer, dpop_private_key) = match dpop_key_store()?.open_or_generate(name) {
            Ok(key) => (key, String::new()),
            Err(SigningKeyError::NotAvailable) => {
                tracing::info!(
                    profile = name,
                    "no hardware key storage available on this device, using a software DPoP key"
                );
                software()?
            }
            Err(e) => {
                tracing::warn!(
                    profile = name,
                    error = %e,
                    "hardware DPoP key generation failed, falling back to a software key"
                );
                software()?
            }
        };
        let hardware_backed = signer.hardware_protected();
        let dpop_key_backend = if signer.backend() == KeyBackend::Hardware {
            DpopKeyBackend::Hardware
        } else {
            DpopKeyBackend::Software
        };

        self.settings()
            .await
            .profile_management
            .check_url(&authentik_url)?;
        self.pending_dpop.lock().await.insert(
            name.to_owned(),
            PendingDpopKey {
                backend: dpop_key_backend,
                private_key: dpop_private_key,
                app_slug,
            },
        );
        tracing::info!(
            profile = name,
            hardware_backed,
            "prepared DPoP key for profile"
        );
        Ok((signer, hardware_backed))
    }

    /// Store a new profile, activate it if no profile is active yet and wait for its token manager.
    /// With `dpop_bound`, the key from a prior [`Self::prepare_dpop_key`] is carried over;
    /// otherwise the profile is stored without a `DPoP` key.
    pub async fn setup_profile(
        &self,
        name: &str,
        mut profile: ConfigV1Profile,
        dpop_bound: bool,
    ) -> Result<()> {
        let pending = self.pending_dpop.lock().await.remove(name);
        apply_pending_dpop(&mut profile, pending, dpop_bound, name)?;
        {
            let mut cfg = self.cfg.write().await;
            let rules = cfg.settings.effective().profile_management;
            rules.check_url(&profile.authentik_url)?;
            rules.check_dpop(profile.dpop_enabled())?;
            cfg.profiles.insert(name.to_owned(), profile);
            // A fresh config names a `default` profile that doesn't exist yet.
            if !cfg.profiles.contains_key(&cfg.active_profile) {
                name.clone_into(&mut cfg.active_profile);
            }
        }
        self.cfg.save().await?;
        self.gtm.wait_for_profile(name).await;
        tracing::info!(profile = name, "setup new profile");
        Ok(())
    }

    /// The signer and app of the key [`Self::prepare_dpop_key`] made for a login
    /// of `name` that is still in progress, if any.
    pub async fn pending_dpop_signer(&self, name: &str) -> Option<Result<(DpopSigner, String)>> {
        let pending = self.pending_dpop.lock().await;
        let key = pending.get(name)?;
        Some(
            dpop_signer_for(key.backend, &key.private_key, name)
                .and_then(|s| s.ok_or_else(|| eyre!("pending DPoP key has no backend")))
                .map(|s| (s, key.app_slug.clone())),
        )
    }

    /// Status of all profiles, renewing expired access tokens on the way.
    pub async fn list_profiles(&self) -> Vec<Profile> {
        let snapshot: Vec<_> = {
            let cfg = self.cfg.read().await;
            cfg.profiles
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let mut profiles = vec![];
        for (name, c_prof) in snapshot {
            let mut profile = Profile {
                name: name.clone(),
                username: c_prof.username.clone(),
                authentik_url: c_prof.authentik_url.clone(),
                dpop_bound: c_prof.dpop_enabled(),
                status: ProfileStatus::Failed.into(),
                ..Default::default()
            };
            let Some(ptm) = self.gtm.for_profile(&name).await else {
                let reason = self.gtm.creation_failure(&name).await;
                tracing::warn!(profile = name, "no token manager for profile: {reason:?}");
                profiles.push(profile);
                continue;
            };
            // Renewal errors are reflected by failure() below.
            if let Ok(claims) = ptm.token().await.and_then(|t| t.claims()) {
                profile.username = claims.preferred_username;
                profile.last_renewed = Some(claims.iat.into());
                profile.next_renew = Some(claims.exp.into());
                profile.status = ProfileStatus::Active.into();
            }
            if let Some(f) = ptm.failure().await {
                tracing::warn!(profile = name, "last renewal failed: {}", f.error);
                profile.status = if f.reauth {
                    ProfileStatus::ReauthRequired
                } else {
                    ProfileStatus::Failed
                }
                .into();
            }
            profiles.push(profile);
        }
        profiles
    }

    /// [`Self::list_profiles`] with each profile's cached avatar.
    pub async fn profile_views(&self) -> Vec<ProfileView> {
        let profiles = self.list_profiles().await;
        let cfg = self.cfg.read().await;
        profiles
            .into_iter()
            .map(|profile| ProfileView {
                avatar: cfg
                    .profiles
                    .get(&profile.name)
                    .map_or_default(|p| p.avatar.clone()),
                profile,
            })
            .collect()
    }

    /// Make an existing profile the active one.
    pub async fn switch_profile(&self, name: &str) -> Result<()> {
        {
            let mut cfg = self.cfg.write().await;
            if !cfg.profiles.contains_key(name) {
                bail!("profile '{name}' not found");
            }
            name.clone_into(&mut cfg.active_profile);
        }
        self.cfg.save().await?;
        tracing::info!(profile = name, "switched active profile");
        Ok(())
    }

    /// Remove a profile. If it was active, another remaining profile (if any) becomes active.
    pub async fn delete_profile(&self, name: &str) -> Result<()> {
        {
            let mut cfg = self.cfg.write().await;
            if !cfg
                .settings
                .effective()
                .profile_management
                .allow_delete
                .unwrap_or(true)
            {
                bail!("deleting profiles is disabled by policy");
            }
            if cfg.profiles.remove(name).is_none() {
                bail!("profile '{name}' not found");
            }
            if cfg.active_profile == name {
                cfg.active_profile = cfg.profiles.keys().next().cloned().unwrap_or_default();
            }
        }
        self.cfg.save().await?;
        tracing::info!(profile = name, "deleted profile");
        Ok(())
    }

    pub async fn start(self) -> Result<()> {
        let wg = WaitGroup::new();

        let w_grpc = wg.worker();
        let ssh_enabled = self.settings().await.ssh.enabled.unwrap_or(true);

        let shared = Arc::new(self);
        let shared_grpc = Arc::clone(&shared);

        tokio::spawn(async move {
            match AgentGRPCServer::new(shared_grpc).start().await {
                Ok(()) => (),
                Err(e) => {
                    tracing::error!("Failed to start grpc server: {e:?}");
                }
            }
            drop(w_grpc);
        });
        // Not awaited: it runs for as long as the agent does, or stops at once where
        // ak-sysd has no sign-in to hand over.
        tokio::spawn(crate::handoff::run(Arc::clone(&shared)));
        if ssh_enabled {
            let w_ssh = wg.worker();
            tokio::spawn(async move {
                let ssh = match AgentSSHServer::new(Arc::clone(&shared)) {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::error!("failed to create ssh agent: {e:?}");
                        return;
                    }
                };
                if let Err(e) = ssh.start().await {
                    tracing::error!("failed to start ssh agent: {e:?}");
                }
                drop(w_ssh);
            });
        } else {
            tracing::info!("ssh-agent: disabled by settings");
        }
        wg.wait().await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ak_platform::storage::cfgmgr::testutils::test_config_manager;

    use super::*;
    use crate::token::testutils::gtm_test_lock;

    fn software_pending() -> Result<(SoftwareSigningKey, PendingDpopKey)> {
        let key = SoftwareSigningKey::generate();
        let pending = PendingDpopKey {
            backend: DpopKeyBackend::Software,
            private_key: key.to_pkcs8_pem()?,
            app_slug: "app".to_owned(),
        };
        Ok((key, pending))
    }

    fn profile_with_key(key: &SoftwareSigningKey) -> Result<ConfigV1Profile> {
        let mut p = ConfigV1Profile::from_tokens(
            "https://authentik.example".to_owned(),
            "app".to_owned(),
            "client".to_owned(),
            String::new(),
            String::new(),
        );
        p.dpop_key_backend = DpopKeyBackend::Software;
        p.set_dpop_private_key(&key.to_pkcs8_pem()?);
        Ok(p)
    }

    fn profile_thumbprint(p: &ConfigV1Profile) -> Result<String> {
        let signer = p.dpop_signer("p")?.ok_or_eyre("profile has no DPoP key")?;
        thumbprint(signer.as_ref())
    }

    #[test]
    fn bound_login_takes_prepared_key() -> Result<()> {
        let (old, _) = software_pending()?;
        let (new, pending) = software_pending()?;
        let mut p = profile_with_key(&old)?;
        apply_pending_dpop(&mut p, Some(pending), true, "p")?;
        assert_eq!(profile_thumbprint(&p)?, thumbprint(&new)?);
        Ok(())
    }

    #[test]
    fn unbound_login_drops_prepared_key() -> Result<()> {
        let (_, pending) = software_pending()?;
        let mut p = ConfigV1Profile::from_tokens(
            "https://authentik.example".to_owned(),
            "app".to_owned(),
            "client".to_owned(),
            String::new(),
            String::new(),
        );
        apply_pending_dpop(&mut p, Some(pending), false, "p")?;
        assert!(!p.dpop_enabled());
        Ok(())
    }

    #[test]
    fn bound_login_without_prepared_key_fails() -> Result<()> {
        let (old, _) = software_pending()?;
        let mut p = profile_with_key(&old)?;
        assert!(apply_pending_dpop(&mut p, None, true, "p").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn pending_key_signs_without_touching_profile() -> Result<()> {
        let _guard = gtm_test_lock().lock().unwrap_or_else(|e| e.into_inner());
        let (old, _) = software_pending()?;
        let (new, pending) = software_pending()?;

        let cfg = test_config_manager::<ConfigV1>();
        cfg.write()
            .await
            .profiles
            .insert("p".to_owned(), profile_with_key(&old)?);
        let agent = Agent {
            gtm: Arc::new(GlobalTokenManager::new(Arc::clone(&cfg), EventBus::new()).await?),
            cfg: Arc::clone(&cfg),
            bus: EventBus::new(),
            pending_dpop: PendingDpopKeys::default(),
        };
        assert!(agent.pending_dpop_signer("p").await.is_none());

        agent
            .pending_dpop
            .lock()
            .await
            .insert("p".to_owned(), pending);
        let (signer, app_slug) = agent
            .pending_dpop_signer("p")
            .await
            .ok_or_eyre("no pending key")??;
        assert_eq!(thumbprint(signer.as_ref())?, thumbprint(&new)?);
        assert_eq!(app_slug, "app");

        // Until the login is saved, the profile keeps signing with its own key.
        let cfg = cfg.read().await;
        let p = cfg.profiles.get("p").ok_or_eyre("profile gone")?;
        assert_eq!(profile_thumbprint(p)?, thumbprint(&old)?);
        Ok(())
    }
}
