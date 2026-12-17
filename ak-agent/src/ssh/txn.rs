use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use ak_platform::{
    http::ReqwestResponseError as _, net::server::creds::ProcCredentials, string::PlatformString,
};
use ak_platform_authz::{AuthorizeAction, Operation, caller_of};
use authentik_client::apis::{Error, endpoints_api::endpoints_agents_connectors_auth_fed_create};
use eyre::{OptionExt as _, Result, WrapErr as _, bail};
use reqwest::StatusCode;
use serde::Deserialize;
use ssh_agent_lib::agent::Session;
use ssh_key::{Certificate, HashAlg, PrivateKey, public::KeyData};
use uuid::Uuid;

use crate::{
    Agent,
    ssh::{passthrough::is_passthrough_host, txn_keys::generate_cert},
};

/// Dispatched when authentik refuses (HTTP 403) to issue a certificate for an SSH host.
#[derive(Clone, Debug)]
pub struct SshAccessDenied {
    pub profile: String,
    /// `SHA256:…` fingerprint of the host key, as `ssh` shows it.
    pub host_fingerprint: String,
    /// Command line that started the connection, e.g. `ssh user@host`.
    pub command: Option<String>,
}

impl SshAccessDenied {
    pub fn notification(&self) -> (&'static str, String) {
        let body = match &self.command {
            Some(cmd) => format!("authentik denied '{cmd}' (profile '{}').", self.profile),
            None => format!(
                "authentik denied access to host {} (profile '{}').",
                self.host_fingerprint, self.profile
            ),
        };
        ("SSH access denied", body)
    }
}

pub struct SSHAgentTransaction {
    pub agent: Arc<Agent>,
    pub priv_key: Arc<PrivateKey>,
    /// Profile pinned by the socket; `None` follows the active profile.
    pub profile: Option<String>,
    pub creds: ProcCredentials,
    pub host_key: Option<KeyData>,
    pub session_id: Option<Vec<u8>>,
    pub cert: Option<Arc<Certificate>>,
    /// authentik denied this host; don't ask (and notify) again on this connection.
    pub denied: bool,
    pub id: Uuid,
}

#[derive(Deserialize)]
struct UserInfo {
    preferred_username: String,
}

impl SSHAgentTransaction {
    async fn profile(&self) -> String {
        match &self.profile {
            Some(p) => p.clone(),
            None => self.agent.cfg.read().await.active_profile.clone(),
        }
    }

    pub(crate) async fn ensure_cert(&mut self) -> Option<Arc<Certificate>> {
        if let Some(c) = &self.cert {
            return Some(Arc::clone(c));
        }
        if self.denied {
            return None;
        }

        let host_key = if let Some(k) = &self.host_key {
            k.clone()
        } else {
            tracing::debug!("ssh-agent: ensure_cert: no host key set yet");
            return None;
        };

        let profile = self.profile().await;
        let Some(token_mgr) = self.agent.gtm.for_profile(profile.clone()).await else {
            tracing::warn!(
                profile = profile,
                "ssh-agent: ensure_cert: profile not found"
            );
            return None;
        };

        let root_token = match token_mgr.token().await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("ssh-agent: ensure_cert: failed to get root token: {e:?}");
                return None;
            }
        };

        let username = match root_token.claims() {
            Ok(c) => c.preferred_username,
            Err(e) => {
                tracing::debug!(
                    "ssh-agent: ensure_cert: access token has no usable profile claims: {e:?}"
                );
                match self.get_userinfo_username(&profile).await {
                    Ok(username) => username,
                    Err(userinfo_error) => {
                        tracing::warn!(
                            "ssh-agent: ensure_cert: failed to get username from userinfo: \
                             {userinfo_error:?}"
                        );
                        return None;
                    }
                }
            }
        };

        let (host_token_str, expires_in) = match self.get_host_token(&host_key).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("ssh-agent: ensure_cert: failed to get host token: {e:?}");
                return None;
            }
        };

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let valid_before = now_secs.saturating_add(u64::try_from(expires_in).unwrap_or(0));

        let cert = match generate_cert(
            &self.priv_key,
            &username,
            &host_key,
            &host_token_str,
            valid_before,
        ) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("ssh-agent: ensure_cert: failed to generate cert: {e:?}");
                return None;
            }
        };

        let cert = Arc::new(cert);
        self.cert = Some(Arc::clone(&cert));
        Some(cert)
    }

    /// Returns a client connected to the configured fallback/passthrough SSH
    /// agent, if this session's host should be routed there instead of
    /// authentik: either because it's a well-known non-authentik host (skips
    /// straight there, no prompt) or because authentik doesn't recognize the
    /// host (`ensure_cert` came back empty).
    pub(crate) async fn fallback_agent(&mut self) -> Option<Box<dyn Session>> {
        let settings = self.agent.settings().await;
        let fallback_cfg = settings.ssh_fallback_agent?;

        let use_fallback = match &self.host_key {
            Some(host_key)
                if is_passthrough_host(
                    host_key,
                    settings.ssh.builtin_passthrough_hosts.unwrap_or(true),
                    &fallback_cfg.extra_passthrough_hosts,
                ) =>
            {
                true
            }
            _ => self.ensure_cert().await.is_none(),
        };
        if !use_fallback {
            return None;
        }

        match ak_platform::net::client::connect_stream(PlatformString::new_with_default(
            &fallback_cfg.socket_path,
        ))
        .await
        {
            Ok(stream) => Some(Box::new(ssh_agent_lib::client::Client::new(stream))),
            Err(e) => {
                tracing::warn!("ssh-agent: failed to connect to fallback agent: {e:?}");
                None
            }
        }
    }

    async fn get_userinfo_username(&self, profile_name: &str) -> Result<String> {
        let profile = {
            let cfg = self.agent.cfg.read().await;
            cfg.profiles
                .get(profile_name)
                .ok_or_else(|| eyre::eyre!("profile {profile_name} not found"))?
                .clone()
        };
        let userinfo_url = format!("{}/application/o/userinfo/", profile.authentik_url);
        let response = profile
            .authenticated_http_client()?
            .get(userinfo_url)
            .send()
            .await?
            .error_with_response()
            .await?;
        Ok(response.json::<UserInfo>().await?.preferred_username)
    }

    async fn get_host_token(&mut self, host_key: &KeyData) -> Result<(String, i64)> {
        let profile = {
            let profile = self.profile().await;
            let cfg = self.agent.cfg.read().await;
            cfg.profiles
                .get(&profile)
                .ok_or_else(|| eyre::eyre!("profile {} not found", profile))?
                .clone()
        };

        let pk = ssh_key::PublicKey::from(host_key.clone());
        let host_key_str = pk
            .to_openssh()
            .wrap_err("failed to serialize host public key")?;
        let host_key_trimmed = host_key_str.trim().to_owned();

        self.authorize(&host_key_trimmed).await?;

        let device_name = format!("localhost {host_key_trimmed}");
        let api_config = profile.api_config()?;

        let dt = match endpoints_agents_connectors_auth_fed_create(&api_config, &device_name).await
        {
            Ok(dt) => dt,
            Err(Error::ResponseError(r)) if r.status == StatusCode::FORBIDDEN => {
                self.denied = true;
                self.agent.bus.dispatch(SshAccessDenied {
                    profile: self.profile().await,
                    host_fingerprint: pk.fingerprint(HashAlg::Sha256).to_string(),
                    command: caller_of(&self.creds)
                        .await
                        .ok()
                        .and_then(|c| c.parent_cmdline().map(str::to_owned)),
                });
                bail!("authentik denied access to host: {}", r.content);
            }
            Err(e) => bail!("{e}"),
        };

        Ok((dt.token, i64::from(dt.expires_in.unwrap_or_default())))
    }

    async fn authorize(&self, host_key_str: &str) -> Result<()> {
        let hk1 = host_key_str.to_owned();

        let settings = self.agent.settings().await;
        let account = self.agent.prompt_account(&self.profile().await).await;
        let result = AuthorizeAction::build(Operation::SshLogin)
            .with_message(move |c| {
                let cmd = c
                    .parent_cmdline()
                    .ok_or_eyre("caller has no parent process")?;
                Ok(PlatformString::new()
                    .with_darwin(format!("authorize access device '{hk1}' in '{cmd}'"))
                    .with_windows(format!("'{hk1}' is attempting to access '{cmd}'"))
                    .with_linux(format!("'{hk1}' is attempting to access '{cmd}'")))
            })
            .with_scope(host_key_str)
            .with_target("SSH", host_key_str)
            .with_timeouts(settings.authorization.remember(Operation::SshLogin))
            .with_custom_prompt(settings.experimental.custom_prompt.unwrap_or(false))
            .with_account(account)
            .prompt(self.creds.clone())
            .await?;

        if !result {
            bail!("authorization denied by user");
        }
        Ok(())
    }
}
