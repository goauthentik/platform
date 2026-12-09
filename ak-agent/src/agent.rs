use std::sync::Arc;

use ak_platform::events::EventBus;
use ak_platform::generated::agent_ctrl::{Profile, ProfileStatus};
use ak_platform::paths::xdg_config_path;
use ak_platform::storage::cfgmgr::ConfigManager;
use ak_platform_authz::PromptAccount;
use eyre::{Result, bail};
use waitgroup::WaitGroup;

use crate::config::{ConfigV1, ConfigV1Profile, Settings};
use crate::grpc::AgentGRPCServer;
use crate::ssh::AgentSSHServer;
use crate::token::{global::GlobalTokenManager, parse_unverified};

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
        Ok(Agent {
            gtm: Arc::new(GlobalTokenManager::new(Arc::clone(&cfg), bus.clone()).await?),
            cfg,
            bus,
        })
    }

    pub async fn settings(&self) -> Settings {
        self.cfg.read().await.settings.effective()
    }

    /// The account of `profile`, as authorization prompts show it.
    pub async fn prompt_account(&self, profile: &str) -> Option<PromptAccount> {
        let cfg = self.cfg.read().await;
        let p = cfg.profiles.get(profile)?;
        Some(PromptAccount {
            profile: profile.to_owned(),
            // Only shown, so the unverified claims of our own token are fine.
            username: parse_unverified(&p.access_token())
                .map(|c| c.preferred_username)
                .unwrap_or_default(),
            authentik_url: p.authentik_url.clone(),
        })
    }

    /// Store a new profile, activate it if no profile is active yet and wait for its token manager.
    pub async fn setup_profile(&self, name: &str, profile: ConfigV1Profile) -> Result<()> {
        {
            let mut cfg = self.cfg.write().await;
            let rules = cfg.settings.effective().profile_management;
            rules.check_url(&profile.authentik_url)?;
            rules.check_dpop(profile.dpop_enabled())?;
            cfg.profiles.insert(name.to_owned(), profile);
            if cfg.active_profile.is_empty() {
                cfg.active_profile = name.to_owned();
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
                authentik_url: c_prof.authentik_url.clone(),
                dpop_bound: c_prof.dpop_enabled(),
                status: ProfileStatus::Failed as i32,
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
                profile.status = ProfileStatus::Active as i32;
            }
            if let Some(f) = ptm.failure().await {
                tracing::warn!(profile = name, "last renewal failed: {}", f.error);
                profile.status = if f.reauth {
                    ProfileStatus::ReauthRequired
                } else {
                    ProfileStatus::Failed
                } as i32;
            }
            profiles.push(profile);
        }
        profiles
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
            let grpc = match AgentGRPCServer::new(shared_grpc).await {
                Ok(grpc) => grpc,
                Err(e) => {
                    tracing::error!("Failed to start grpc server: {e:?}");
                    return;
                }
            };
            match grpc.start().await {
                Ok(_) => (),
                Err(e) => {
                    tracing::error!("Failed to start grpc server: {e:?}");
                }
            };
            drop(w_grpc);
        });
        if ssh_enabled {
            let w_ssh = wg.worker();
            tokio::spawn(async move {
                let ssh = match AgentSSHServer::new(Arc::clone(&shared)).await {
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
