//! Runs the agent and carries out what the app asks for.

use std::sync::{Arc, Mutex};

use ak_agent::{
    Agent,
    diagnostics::Report,
    ssh::txn::SshAccessDenied,
    token::{global::ProfilesReconciled, profile::ProfileReauthRequired},
    ui,
};
use ak_platform::{client::domain, log::LogBuilder, string::PlatformString};
use eyre::{Result, WrapErr as _, eyre};
use sentry::ClientInitGuard;
use tokio::runtime::Runtime;
use url::Url;

use crate::{
    settings::{SettingsChange, SettingsState},
    types::{
        Authorization, Avatar, DeepLink, Diagnostics, Domain, McpClient, Profiles, Ssh, Versions,
    },
};

/// An error with a message for the user.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum AgentError {
    #[error("{0}")]
    Failed(String),
}

impl From<eyre::Report> for AgentError {
    fn from(e: eyre::Report) -> Self {
        Self::Failed(format!("{e:#}"))
    }
}

/// Told about what happens in the agent, from any thread.
#[uniffi::export(with_foreign)]
pub trait AgentListener: Send + Sync {
    /// Profiles or their state changed.
    fn profiles_changed(&self);
    fn reauth_required(&self, title: String, body: String);
    fn ssh_access_denied(&self, title: String, body: String);
}

/// Gets the URL a sign-in continues at.
#[uniffi::export(with_foreign)]
pub trait SignInListener: Send + Sync {
    fn open_url(&self, url: String);
}

/// What a new profile signs in to.
#[derive(Clone, Debug, uniffi::Record)]
pub struct NewProfile {
    pub name: String,
    pub authentik_url: String,
    pub client_id: String,
    pub app_slug: String,
}

#[derive(uniffi::Object)]
pub struct AgentCore {
    agent: Agent,
    rt: Runtime,
    /// Held while settings are read, changed and saved, so no change gets lost.
    settings: tokio::sync::Mutex<()>,
    /// Reports what's pending when the app quits.
    sentry: Mutex<Option<ClientInitGuard>>,
}

impl AgentCore {
    /// Runs `work` on the agent's own runtime, as Swift's threads have none.
    async fn run<T, F>(&self, work: F) -> Result<T, AgentError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        self.rt
            .spawn(work)
            .await
            .unwrap_or_else(|e| Err(eyre!(e)))
            .map_err(AgentError::from)
    }
}

#[uniffi::export]
impl AgentCore {
    /// Sets up logging and error reporting and loads the configuration. Call it once, before other
    /// threads are started.
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, AgentError> {
        let mut opts = ak_meta::sentry_options();
        opts.auto_session_tracking = true;
        let sentry = ak_meta::sentry_init("ak-agent-desktop", opts);
        LogBuilder::new(PlatformString::new())
            .with_default_filters()
            .enable();
        tracing::trace!("authentik Agent Desktop v{}", ak_meta::full_version());

        let rt = tokio::runtime::Builder::new_multi_thread()
            .thread_name("ak-agent-desktop")
            .enable_all()
            .build()
            .wrap_err("failed to create runtime")?;
        let agent = rt.block_on(Agent::new())?;
        Ok(Arc::new(Self {
            agent,
            rt,
            settings: tokio::sync::Mutex::default(),
            sentry: Mutex::new(Some(sentry)),
        }))
    }

    /// Starts serving other apps.
    pub fn start(&self, listener: Arc<dyn AgentListener>) {
        let bus = &self.agent.bus;
        let l = Arc::clone(&listener);
        // Reconciled, not config reload: the UI must not refresh before new profiles' managers
        // exist.
        bus.on(move |_: ProfilesReconciled| {
            l.profiles_changed();
            async {}
        });
        let l = Arc::clone(&listener);
        bus.on(move |e: ProfileReauthRequired| {
            let (title, body) = e.notification();
            l.reauth_required(title.to_owned(), body);
            l.profiles_changed();
            async {}
        });
        bus.on(move |e: SshAccessDenied| {
            let (title, body) = e.notification();
            listener.ssh_access_denied(title.to_owned(), body);
            async {}
        });
        let agent = self.agent.clone();
        self.rt.spawn(async move {
            if let Err(e) = agent.start().await {
                tracing::error!("agent exited with error: {e:?}");
            }
        });
        self.rt
            .spawn(ak_platform::version::send_startup_analytics(None));
    }

    /// Sends pending error reports. The process exits right after, which doesn't drop anything.
    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.sentry.lock() {
            drop(guard.take());
        }
    }

    /// Requests since the agent started, newest first.
    pub fn authorizations(&self) -> Vec<Authorization> {
        Authorization::list(&ak_platform_authz::history())
    }

    pub async fn profiles(&self) -> Result<Profiles, AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            let profiles = ui::profile::ProfileSummary::from_views(agent.profile_views().await);
            let active = agent.cfg.read().await.active_profile.clone();
            Ok(Profiles {
                profiles: profiles.into_iter().map(Into::into).collect(),
                active,
            })
        })
        .await
    }

    /// The account's current picture; [`Profiles`] has the one from the last renewal.
    pub async fn avatar(&self, profile: String) -> Result<Option<Avatar>, AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            let info = agent.user_info(&profile).await?;
            Ok(ui::profile::Avatar::parse(&info.user.avatar).map(Avatar::from))
        })
        .await
    }

    /// Signs in and saves the result as a profile.
    pub async fn add_profile(
        &self,
        profile: NewProfile,
        listener: Arc<dyn SignInListener>,
    ) -> Result<(), AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            let p = &profile;
            if [&p.name, &p.authentik_url, &p.client_id, &p.app_slug]
                .iter()
                .any(|f| f.trim().is_empty())
            {
                return Err(eyre!("Fill in all fields."));
            }
            if Url::parse(p.authentik_url.trim()).is_err() {
                return Err(eyre!("Enter a valid URL, e.g. https://authentik.company."));
            }
            agent
                .login(
                    p.name.trim(),
                    p.authentik_url.trim().to_owned(),
                    p.client_id.trim().to_owned(),
                    p.app_slug.trim().to_owned(),
                    move |url| {
                        listener.open_url(url.to_string());
                        Ok(())
                    },
                )
                .await
        })
        .await
    }

    pub async fn reauth_profile(
        &self,
        name: String,
        listener: Arc<dyn SignInListener>,
    ) -> Result<(), AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            agent
                .reauth(&name, move |url| {
                    listener.open_url(url.to_string());
                    Ok(())
                })
                .await
        })
        .await
    }

    pub async fn activate_profile(&self, name: String) -> Result<(), AgentError> {
        let agent = self.agent.clone();
        self.run(async move { agent.switch_profile(&name).await })
            .await
    }

    pub async fn delete_profile(&self, name: String) -> Result<(), AgentError> {
        let agent = self.agent.clone();
        self.run(async move { agent.delete_profile(&name).await })
            .await
    }

    pub async fn settings(&self) -> Result<SettingsState, AgentError> {
        let agent = self.agent.clone();
        self.run(async move { Ok(SettingsState::new(&agent.settings_view().await)) })
            .await
    }

    /// Saves one change and returns the settings with it.
    pub async fn change_settings(
        &self,
        change: SettingsChange,
    ) -> Result<SettingsState, AgentError> {
        let _guard = self.settings.lock().await;
        let agent = self.agent.clone();
        self.run(async move {
            let next = change.apply(&agent.settings_view().await)?;
            agent.set_settings(next).await?;
            Ok(SettingsState::new(&agent.settings_view().await))
        })
        .await
    }

    /// Shows the authorization prompt as configured. True if it was approved.
    pub async fn test_prompt(&self) -> Result<bool, AgentError> {
        let agent = self.agent.clone();
        self.run(async move { agent.test_prompt().await }).await
    }

    pub async fn ssh(&self) -> Result<Ssh, AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            let config = ak_agent::ssh::status::config(&agent).await?;
            let status = ak_agent::ssh::status::status(&agent).await?;
            Ok(Ssh::new(&config, &status, &agent.settings().await))
        })
        .await
    }

    /// The agent SSH uses without this one, suggested as the fallback agent.
    pub async fn system_ssh_agent(&self) -> Result<Option<String>, AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            Ok(ak_agent::ssh::status::config(&agent)
                .await?
                .system_socket_path)
        })
        .await
    }

    /// Looks for updates unless that's turned off.
    pub async fn versions(&self) -> Result<Versions, AgentError> {
        let agent = self.agent.clone();
        self.run(async move {
            let check = agent.settings().await.telemetry.update_check;
            Ok(ak_platform::version::versions(check.unwrap_or(true))
                .await
                .into())
        })
        .await
    }

    pub async fn domain(&self) -> Result<Option<Domain>, AgentError> {
        self.run(async { Ok(Domain::joined(domain::list().await?)) })
            .await
    }

    /// Asks for an administrator.
    pub async fn join_domain(
        &self,
        name: String,
        authentik_url: String,
        token: String,
    ) -> Result<(), AgentError> {
        self.run(async move {
            let (name, url) = (name.trim(), authentik_url.trim());
            if !valid_domain_name(name) {
                return Err(eyre!(
                    "The name may only contain letters, digits and dashes, and must start with a \
                     letter or digit."
                ));
            }
            if Url::parse(url).is_err() || token.is_empty() {
                return Err(eyre!("Enter the authentik URL and the enrollment token."));
            }
            domain::join(name.to_owned(), url.to_owned(), token).await
        })
        .await
    }

    /// Asks for an administrator.
    pub async fn leave_domain(&self, name: String) -> Result<(), AgentError> {
        self.run(domain::leave(name)).await
    }

    pub async fn diagnostics(&self) -> Result<Diagnostics, AgentError> {
        let agent = self.agent.clone();
        self.run(
            async move { Ok(ui::diagnostics::Page::new(&Report::gather(&agent).await).into()) },
        )
        .await
    }

    pub async fn logs(&self, system: bool) -> Result<String, AgentError> {
        self.run(ak_agent::diagnostics::logs(system)).await
    }

    /// Registers this app with Launch Services again, so macOS finds its SSO extension.
    pub async fn reregister_app(&self) -> Result<(), AgentError> {
        self.run(ak_agent::diagnostics::reregister_app()).await
    }
}

fn valid_domain_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `None` for URLs that aren't links into this app.
#[uniffi::export]
pub fn parse_deep_link(url: &str) -> Option<DeepLink> {
    let ui::DeepLink::Open { page } = ui::DeepLink::parse(url)?;
    Some(DeepLink {
        page: page.map(Into::into),
    })
}

#[uniffi::export]
pub fn mcp_clients() -> Vec<McpClient> {
    ui::mcp::clients().into_iter().map(Into::into).collect()
}

#[uniffi::export]
pub fn is_debug_build() -> bool {
    cfg!(debug_assertions)
}

/// Made-up authorizations covering each state the list can show; empty in release builds.
#[uniffi::export]
pub fn mock_authorizations() -> Vec<Authorization> {
    #[cfg(debug_assertions)]
    return Authorization::list(&ui::mock::authorizations());
    #[cfg(not(debug_assertions))]
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Page;

    #[test]
    fn domain_names() {
        assert!(valid_domain_name("ak"));
        assert!(valid_domain_name("1-a"));
        for name in ["", "-ak", "a.b", "a b", "ä"] {
            assert!(!valid_domain_name(name), "{name}");
        }
    }

    #[test]
    fn deep_links() {
        assert_eq!(
            parse_deep_link("io.goauthentik.platform://open?page=ssh").and_then(|l| l.page),
            Some(Page::Ssh)
        );
        assert_eq!(parse_deep_link("https://example.com"), None);
    }
}
