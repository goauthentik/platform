//! Takes over a sign-in to the OS with authentik from ak-sysd (`sys_handoff`).
//!
//! The user gets a profile without signing in again, and the OS session stays extended
//! while that profile renews (`os-login-handoff-design.md`).
//!
//! Only Linux and Windows sign in to the OS through ak-sysd; elsewhere ak-sysd has no
//! handoff service and this stops at the first call.

use std::{sync::Arc, time::Duration};

use ak_platform::{
    config::Config,
    generated::sys_handoff::{
        ClaimRequest, ClaimResponse, HandoffAvailable, RefreshSessionRequest,
        login_handoff_client::LoginHandoffClient,
    },
    grpc::grpc_endpoint,
    setup::ak::{DEFAULT_APP_SLUG, DEFAULT_CLIENT_ID},
};
use eyre::{Result, WrapErr as _, bail};
use tokio_stream::StreamExt as _;
use tonic::{Code, Status, transport::Channel};

use crate::{agent::Agent, config::ConfigV1Profile, dpop::build_proof};

const SCOPE_BOUND_KEY: &str = "bound_key";
const SCOPES: [&str; 5] = [
    "openid",
    "profile",
    "email",
    "offline_access",
    "goauthentik.io/api",
];
/// How long to wait before reconnecting to ak-sysd after the watch ended.
const RECONNECT_DELAY: Duration = Duration::from_secs(30);
/// How often to extend the OS session from a fresh access token.
const REFRESH_INTERVAL: Duration = Duration::from_mins(5);

async fn client() -> Result<LoginHandoffClient<Channel>> {
    let channel = grpc_endpoint(Config::get().socket_default.for_current()).await?;
    Ok(LoginHandoffClient::new(channel))
}

/// Whether ak-sysd has no handoff service (macOS, or an older ak-sysd).
fn unsupported(status: &Status) -> bool {
    status.code() == Code::Unimplemented
}

/// Claims sign-ins for this user as they come, and extends the OS session they opened.
/// Runs until ak-sysd turns out not to support it.
pub async fn run(agent: Arc<Agent>) {
    tokio::spawn(refresh_sessions(Arc::clone(&agent)));
    loop {
        match watch(&agent).await {
            Ok(()) => tracing::debug!("handoff: watch ended, reconnecting"),
            Err(e) => {
                if e.downcast_ref::<Status>().is_some_and(unsupported) {
                    tracing::debug!("handoff: not supported by ak-sysd");
                    return;
                }
                tracing::debug!("handoff: watch failed: {e:?}");
            }
        }
        tokio::time::sleep(RECONNECT_DELAY).await;
    }
}

async fn watch(agent: &Agent) -> Result<()> {
    let mut client = client().await?;
    let mut stream = client.watch(()).await?.into_inner();
    tracing::debug!("handoff: watching for sign-ins");
    while let Some(available) = stream.next().await {
        let available = available?;
        tracing::debug!(
            domain = available.domain,
            "handoff: sign-in available, claiming"
        );
        if let Err(e) = claim(agent, &mut client, &available).await {
            tracing::warn!(
                domain = available.domain,
                "failed to take over the sign-in to this device: {e:?}"
            );
        }
    }
    Ok(())
}

/// The profile a sign-in to `authentik_url` goes to: an existing one for that
/// server, else a new one named after the ak-sysd domain.
fn profile_for(
    profiles: &std::collections::HashMap<String, ConfigV1Profile>,
    available: &HandoffAvailable,
) -> (String, String, String) {
    let url = available.authentik_url.trim_end_matches('/');
    if let Some((name, p)) = profiles
        .iter()
        .filter(|(_, p)| p.authentik_url.trim_end_matches('/') == url)
        .min_by_key(|(name, _)| (*name).clone())
    {
        return (name.clone(), p.client_id.clone(), p.app_slug.clone());
    }
    let mut name = if available.domain.is_empty() {
        "default".to_owned()
    } else {
        available.domain.clone()
    };
    if profiles.contains_key(&name) {
        name.push_str("-login");
    }
    (
        name,
        DEFAULT_CLIENT_ID.to_owned(),
        DEFAULT_APP_SLUG.to_owned(),
    )
}

async fn claim(
    agent: &Agent,
    client: &mut LoginHandoffClient<Channel>,
    available: &HandoffAvailable,
) -> Result<()> {
    let rules = agent.settings().await.profile_management;
    rules.check_url(&available.authentik_url)?;
    let require_dpop = rules.require_dpop.unwrap_or(false);
    let (name, client_id, app_slug) = profile_for(&agent.cfg.read().await.profiles, available);

    let (signer, _) = agent
        .prepare_dpop_key(&name, available.authentik_url.clone(), app_slug.clone())
        .await
        .wrap_err("failed to prepare DPoP key")?;
    let token_url = format!(
        "{}/application/o/token/",
        available.authentik_url.trim_end_matches('/')
    );
    let bound_scope = SCOPES
        .iter()
        .chain(std::iter::once(&SCOPE_BOUND_KEY))
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let bound = client
        .claim(ClaimRequest {
            client_id: client_id.clone(),
            scope: bound_scope,
            dpop_proof: build_proof(signer.as_ref(), "POST", &token_url, None)?,
        })
        .await;
    let res = match bound {
        // A provider without a `bound_key` mapping drops the scope and refuses the
        // proof; ak-sysd keeps the sign-in for another try without key binding.
        Err(s)
            if !require_dpop
                && s.code() == Code::PermissionDenied
                && s.message().contains("invalid_request") =>
        {
            tracing::debug!("handoff: provider does not support key binding, retrying without");
            client
                .claim(ClaimRequest {
                    client_id: client_id.clone(),
                    scope: SCOPES.join(" "),
                    dpop_proof: String::new(),
                })
                .await
        }
        res => res,
    };
    let res = match res {
        Ok(r) => r.into_inner(),
        // Already claimed (another agent instance), or no longer ours.
        Err(s) if s.code() == Code::NotFound => return Ok(()),
        Err(s) => return Err(s.into()),
    };
    save(agent, &name, client_id, app_slug, res, require_dpop).await
}

async fn save(
    agent: &Agent,
    name: &str,
    client_id: String,
    app_slug: String,
    res: ClaimResponse,
    require_dpop: bool,
) -> Result<()> {
    if res.refresh_token.is_empty() {
        bail!("the server issued no refresh token");
    }
    let dpop_bound = res.scope.split_whitespace().any(|s| s == SCOPE_BOUND_KEY);
    if require_dpop && !dpop_bound {
        bail!("key binding (DPoP) is required by policy, but the tokens aren't key-bound");
    }
    let mut profile = ConfigV1Profile::from_tokens(
        res.authentik_url,
        app_slug,
        client_id,
        res.access_token,
        res.refresh_token,
    );
    profile.os_login = true;
    agent.setup_profile(name, profile, dpop_bound).await?;
    tracing::info!(
        profile = name,
        domain = res.domain,
        "took over the sign-in to this device"
    );
    Ok(())
}

/// Extends the OS session of every profile set up from it, from a fresh access token,
/// so the session lasts as long as authentik keeps the user signed in.
async fn refresh_sessions(agent: Arc<Agent>) {
    let mut interval = tokio::time::interval(REFRESH_INTERVAL);
    loop {
        interval.tick().await;
        let names: Vec<String> = agent
            .cfg
            .read()
            .await
            .profiles
            .iter()
            .filter(|(_, p)| p.os_login)
            .map(|(n, _)| n.clone())
            .collect();
        for name in names {
            match refresh_session(&agent, &name).await {
                Ok(()) => {}
                Err(e) if e.downcast_ref::<Status>().is_some_and(unsupported) => return,
                Err(e) => tracing::debug!(profile = name, "handoff: session not extended: {e:?}"),
            }
        }
    }
}

async fn refresh_session(agent: &Agent, name: &str) -> Result<()> {
    let Some(ptm) = agent.gtm.for_profile(name).await else {
        return Ok(());
    };
    // Renews the access token first if it expired.
    let token = ptm.token().await?;
    let res = client()
        .await?
        .refresh_session(RefreshSessionRequest {
            access_token: token.access_token,
        })
        .await;
    match res {
        Ok(_) => Ok(()),
        // No claimed session for us (another session, or ak-sysd restarted).
        Err(s) if s.code() == Code::NotFound => Ok(()),
        Err(s) => Err(s.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn profile(url: &str, client_id: &str) -> ConfigV1Profile {
        ConfigV1Profile::from_tokens(
            url.to_owned(),
            "app".to_owned(),
            client_id.to_owned(),
            String::new(),
            String::new(),
        )
    }

    fn available(url: &str, domain: &str) -> HandoffAvailable {
        HandoffAvailable {
            authentik_url: url.to_owned(),
            domain: domain.to_owned(),
        }
    }

    #[test]
    fn reuses_profile_for_same_server() {
        let profiles = HashMap::from([
            (
                "work".to_owned(),
                profile("https://ak.example/", "custom-cli"),
            ),
            ("other".to_owned(), profile("https://other.example", "x")),
        ]);
        let (name, client_id, app_slug) =
            profile_for(&profiles, &available("https://ak.example", "ak"));
        assert_eq!(
            (name.as_str(), client_id.as_str(), app_slug.as_str()),
            ("work", "custom-cli", "app")
        );
    }

    #[test]
    fn new_profile_named_after_domain() {
        let profiles = HashMap::from([("ak".to_owned(), profile("https://other.example", "x"))]);
        let (name, client_id, _) = profile_for(&profiles, &available("https://ak.example", "ak"));
        assert_eq!(
            (name.as_str(), client_id.as_str()),
            ("ak-login", DEFAULT_CLIENT_ID)
        );
        let (name, _, _) = profile_for(&HashMap::new(), &available("https://ak.example", "ak"));
        assert_eq!(name, "ak");
    }
}
