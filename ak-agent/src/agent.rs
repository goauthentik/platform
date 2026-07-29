use std::sync::Arc;

use ak_platform::{
    dpop::{
        DpopKeyPair, DpopSigner, LocalDpopProver,
        hardware::{HardwareKeyError, HardwareSigningKey},
    },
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
use authentik_client::{apis::core_api::core_users_me_retrieve, models::SessionUser};
use eyre::{OptionExt as _, Result, WrapErr as _, bail, eyre};
use url::Url;
use waitgroup::WaitGroup;

use crate::{
    config::{ConfigV1, ConfigV1Profile, DpopKeyBackend, Settings, SettingsView},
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
            .prepare_dpop_key(
                name,
                authentik_url.clone(),
                app_slug.clone(),
                client_id.clone(),
            )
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
                jkt: signer.thumbprint()?,
                prover: &LocalDpopProver(&signer),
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

    /// Establish (generating if needed) the `DPoP` key for a profile before the
    /// device flow starts, since its thumbprint must ride the initial
    /// device-authorization request. Creates the profile if it doesn't exist
    /// yet. Returns the signer and whether it is hardware-backed.
    pub async fn prepare_dpop_key(
        &self,
        name: &str,
        authentik_url: String,
        app_slug: String,
        client_id: String,
    ) -> Result<(DpopSigner, bool)> {
        let software = || -> Result<_> {
            let kp = DpopKeyPair::generate();
            let pem = kp.to_pkcs8_pem()?;
            Ok((
                DpopSigner::Software(kp),
                DpopKeyBackend::Software,
                pem,
                false,
            ))
        };
        let (signer, dpop_key_backend, dpop_private_key, hardware_backed) =
            match HardwareSigningKey::open_or_generate(name) {
                Ok(hw) => (
                    DpopSigner::Hardware(hw),
                    DpopKeyBackend::Hardware,
                    String::new(),
                    true,
                ),
                Err(HardwareKeyError::NotAvailable) => {
                    tracing::info!(
                        profile = name,
                        "no hardware key storage available on this device, using a software DPoP \
                         key"
                    );
                    software()?
                }
                Err(HardwareKeyError::Other(e)) => {
                    tracing::warn!(
                        profile = name,
                        error = %e,
                        "hardware DPoP key generation failed, falling back to a software key"
                    );
                    software()?
                }
            };

        {
            let mut cfg = self.cfg.write().await;
            cfg.settings
                .effective()
                .profile_management
                .check_url(&authentik_url)?;
            let profile = cfg.profiles.entry(name.to_owned()).or_insert_with(|| {
                ConfigV1Profile::from_tokens(
                    authentik_url.clone(),
                    app_slug.clone(),
                    client_id.clone(),
                    String::new(),
                    String::new(),
                )
            });
            profile.authentik_url = authentik_url;
            profile.app_slug = app_slug;
            profile.client_id = client_id;
            profile.dpop_key_backend = dpop_key_backend;
            profile.set_dpop_private_key(&dpop_private_key);
        }
        self.cfg.save().await?;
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
        {
            let mut cfg = self.cfg.write().await;
            if dpop_bound {
                let prepared = cfg
                    .profiles
                    .get(name)
                    .filter(|p| p.dpop_enabled())
                    .ok_or_else(|| eyre!("no DPoP key prepared for profile '{name}'"))?;
                profile.dpop_key_backend = prepared.dpop_key_backend;
                profile.set_dpop_private_key(&prepared.dpop_private_key());
            }
            let rules = cfg.settings.effective().profile_management;
            rules.check_url(&profile.authentik_url)?;
            rules.check_dpop(profile.dpop_enabled())?;
            cfg.profiles.insert(name.to_owned(), profile);
            if cfg.active_profile.is_empty() {
                name.clone_into(&mut cfg.active_profile);
            }
        }
        self.cfg.save().await?;
        self.gtm.wait_for_profile(name).await;
        tracing::info!(profile = name, "setup new profile");
        Ok(())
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
