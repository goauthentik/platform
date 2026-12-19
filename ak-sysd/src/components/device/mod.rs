use std::sync::Arc;

use ak_platform::{
    generated::{
        agent::{RequestHeader, ResponseHeader},
        agent_auth::{
            CurrentTokenRequest, agent_auth_client::AgentAuthClient, current_token_request,
        },
        sys_platform::{
            EndpointFlowRequest, EndpointFlowResponse, PlatformEndpointRequest,
            PlatformEndpointResponse,
            system_platform_server::{SystemPlatform, SystemPlatformServer},
        },
    },
    net::server::creds::ProcCredentials,
    paths::SysdSocketID,
    shared::AuthentikClaims,
};
use ak_sysd_core::{is_endpoint_flow, sign_endpoint_token};
use authentik_client::{
    apis::Error as ApiError,
    models::{AgentConfig, DeviceFactsRequest},
};
use eyre::{Context as _, OptionExt as _, Result, bail};
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header,
};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tonic::{Request, Response, Status};

use crate::{
    cfg::domain::LoadedDomain,
    components::{Component, SysdContext, auth::AuthComponent},
    util::to_status,
};

const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 30 * 60;

// disabled until sysd can verify the agent's token. It's signed by the
// agent's OAuth provider, whose key isn't in the domain's `jwks_auth`; exchanging it
// via `auth_fed` first (like the SSH path) would give one that is.
const ADD_CALLER_USER: bool = false;

#[derive(Debug)]
pub struct DeviceComponent {
    ctx: SysdContext,
}

impl DeviceComponent {
    pub fn new(ctx: SysdContext) -> Self {
        Self { ctx }
    }

    /// Gathers device facts off the async runtime.
    ///
    /// `ak_platform_facts::gather` drives the in-process osquery engine over
    /// blocking C++ FFI and routinely takes several seconds (it runs ten
    /// tables, including the `processes`/`users`/`groups` ones), so calling it
    /// directly from a task stalls every other task on that worker thread.
    ///
    /// Which facts are gathered comes from the `facts` section of the sysd
    /// config. It's read on every call, so a reloaded config applies from the
    /// next checkin.
    async fn gather_facts(ctx: &SysdContext) -> Result<DeviceFactsRequest> {
        let opts = ctx.cfg.read().await.facts.clone();
        tokio::task::spawn_blocking(move || ak_platform_facts::gather_with(&opts))
            .await
            .map_err(|e| eyre::eyre!("gathering device facts failed: {e}"))
    }

    /// Runs one checkin cycle for a single domain by name. Exposed
    /// separately from the background loop so `ctrl`'s `domain_enroll` can
    /// trigger an immediate checkin right after enrollment.
    #[tracing::instrument(skip_all, fields(domain_name))]
    pub async fn checkin_domain(&self, domain_name: &str) -> Result<()> {
        tracing::info!("Checking in...");
        let domains = self.ctx.domains.domains().await;
        let Some(domain) = domains.iter().find(|d| d.cfg.domain == domain_name) else {
            bail!("domain not found: {domain_name}");
        };
        let facts = Self::gather_facts(&self.ctx).await?;
        checkin(&self.ctx, domain, facts).await
    }

    /// Asks the caller's agent for its token and returns its verified claims. The agent
    /// only answers for callers running as its own user, so a caller can't get another
    /// user's identity by pointing sysd at their agent.
    async fn caller_claims(
        &self,
        caller: Option<ProcCredentials>,
        req: &PlatformEndpointRequest,
        remote: AgentConfig,
    ) -> Result<AuthentikClaims> {
        let caller = caller.ok_or_eyre("no peer credentials")?;
        let caller_pid = u32::try_from(caller.pid())?;
        ensure_callers_socket(&req.agent_socket, &caller)?;
        let channel = ak_platform::grpc::grpc_endpoint(req.agent_socket.clone()).await?;
        let token = AgentAuthClient::new(channel)
            .get_current_token(CurrentTokenRequest {
                header: Some(RequestHeader {
                    profile: req.profile.clone(),
                }),
                r#type: i32::from(current_token_request::Type::Verified),
                caller_pid,
            })
            .await?
            .into_inner();
        let auth = self
            .ctx
            .registry
            .get::<AuthComponent>("auth")
            .ok_or_eyre("no auth component")?;
        Ok(auth.validate_token(token.raw, Some(remote)).await?.claims)
    }
}

#[tonic::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Component for DeviceComponent {
    fn id() -> &'static str {
        "device"
    }

    async fn start(&self, cancel: CancellationToken) -> Result<()> {
        let ctx = self.ctx.clone();
        tokio::spawn(async move {
            loop {
                let domains = ctx.domains.domains().await;
                for d in domains {
                    let facts = match Self::gather_facts(&ctx).await {
                        Ok(facts) => facts,
                        Err(e) => {
                            tracing::warn!(domain = d.cfg.domain, "{e:?}");
                            continue;
                        }
                    };
                    if let Err(e) = checkin(&ctx, &d, facts).await {
                        tracing::warn!(domain = d.cfg.domain, "{e:?}");
                    }
                }
                let jitter = rand::random::<u64>() % 30;
                let delay = ctx
                    .domains
                    .min_refresh_interval()
                    .await
                    .unwrap_or(DEFAULT_REFRESH_INTERVAL_SECS)
                    + jitter;
                tracing::info!(delay, "Waiting seconds before next checkin...");
                tokio::select! {
                    () = tokio::time::sleep(std::time::Duration::from_secs(delay)) => {}
                    () = cancel.cancelled() => return,
                }
            }
        });
        Ok(())
    }

    fn register(self: Arc<Self>, socket: SysdSocketID, routes: &mut tonic::service::RoutesBuilder) {
        if matches!(socket, SysdSocketID::Default) {
            routes.add_service(SystemPlatformServer::from_arc(self));
        }
    }
}

/// Checks in with a domain. A 403 on a managed domain means the server revoked its
/// device token (e.g. the serial was enrolled again), which never recovers on its own,
/// so re-enroll from the MDM config.
async fn checkin(ctx: &SysdContext, d: &LoadedDomain, facts: DeviceFactsRequest) -> Result<()> {
    let Err(e) =
        authentik_client::apis::endpoints_api::endpoints_agents_connectors_check_in_create(
            &d.api,
            Some(facts),
        )
        .await
    else {
        return Ok(());
    };
    let forbidden = matches!(&e, ApiError::ResponseError(r) if r.status.as_u16() == 403);
    if forbidden && d.cfg.managed {
        tracing::warn!(
            domain = d.cfg.domain,
            "device token rejected, re-enrolling managed domain"
        );
        ctx.domains.load_managed(true).await?;
        // save_domain leaves `remote` empty; challenge signing needs its JWKS.
        ctx.domains.fetch_remote_config(&d.cfg.domain).await?;
    }
    bail!("checkin failed: {e}")
}

/// The agent socket path comes from the caller, so only use the caller's own: on unix
/// one owned by the caller's user, on Windows the agent pipe of the caller's session.
fn ensure_callers_socket(path: &str, caller: &ProcCredentials) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let uid = caller.uid().ok_or_eyre("unknown caller uid")?;
        if std::fs::metadata(path)?.uid() != uid {
            bail!("agent socket is not owned by the caller");
        }
    }
    #[cfg(windows)]
    if path != ak_platform::paths::windows_agent_pipe(u32::try_from(caller.pid())?)? {
        bail!("agent pipe is not the one of the caller's session");
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct EndpointClaims {
    iss: String,
    aud: String,
    atc: String,
    iat: i64,
    exp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    sub: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    jti: Option<String>,
}

#[tonic::async_trait]
impl SystemPlatform for DeviceComponent {
    async fn signed_endpoint_header(
        &self,
        request: Request<PlatformEndpointRequest>,
    ) -> Result<Response<PlatformEndpointResponse>, Status> {
        let caller = request.extensions().get::<ProcCredentials>().cloned();
        let req = request.into_inner();
        let domains = self.ctx.domains.domains().await;

        let header = decode_header(&req.challenge).map_err(to_status)?;
        let kid = header
            .kid
            .ok_or_else(|| Status::invalid_argument("challenge missing kid"))?;

        for d in &domains {
            let Some(remote) = d.remote.read().await.clone() else {
                continue;
            };
            let Some(jwks_challenge) = &remote.jwks_challenge else {
                continue;
            };
            let Ok(jwks_value) = serde_json::to_value(jwks_challenge) else {
                continue;
            };
            let jwks: jsonwebtoken::jwk::JwkSet = match serde_json::from_value(jwks_value) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let Some(jwk) = jwks.find(&kid) else {
                continue;
            };
            let Ok(key) = DecodingKey::from_jwk(jwk) else {
                continue;
            };
            let mut validation = Validation::new(header.alg);
            validation.validate_aud = false;
            if decode::<serde_json::Value>(&req.challenge, &key, &validation).is_err() {
                continue;
            }

            let user = if ADD_CALLER_USER {
                match self.caller_claims(caller.clone(), &req, remote).await {
                    Ok(c) => Some(c),
                    Err(e) => {
                        tracing::debug!("not adding user to endpoint header: {e:?}");
                        None
                    }
                }
            } else {
                None
            };
            let now = chrono::Utc::now().timestamp();
            let claims = EndpointClaims {
                iss: ak_platform_facts::serial().unwrap_or_default(),
                aud: "goauthentik.io/platform/endpoint".to_owned(),
                atc: req.challenge.clone(),
                iat: now,
                exp: now + 5 * 60,
                sub: user.as_ref().and_then(|c| c.sub.clone()),
                jti: user.and_then(|c| c.jti),
            };
            tracing::debug!(
                domain = d.cfg.domain,
                "Siging challenge response with domain"
            );
            let signed = jsonwebtoken::encode(
                &Header::new(Algorithm::HS512),
                &claims,
                &EncodingKey::from_secret(d.cfg.token.as_bytes())
                    .context("failed to parse secret")
                    .map_err(to_status)?,
            )
            .map_err(to_status)?;

            return Ok(Response::new(PlatformEndpointResponse {
                header: Some(ResponseHeader { successful: true }),
                message: signed,
            }));
        }

        Err(Status::permission_denied(
            "challenge did not validate against any loaded domain",
        ))
    }

    async fn endpoint_flow(
        &self,
        request: Request<EndpointFlowRequest>,
    ) -> Result<Response<EndpointFlowResponse>, Status> {
        let url = request.into_inner().url;
        let mut token = String::new();
        for d in self.ctx.domains.domains().await {
            let matched = d.remote.read().await.as_ref().is_some_and(|remote| {
                // Servers before 2027.2 don't send endpoint_flows.
                is_endpoint_flow(
                    &url,
                    &d.cfg.authentik_url,
                    remote.endpoint_flows.as_deref().unwrap_or_default(),
                )
            });
            if matched {
                let serial = ak_platform_facts::serial().map_err(to_status)?;
                token = sign_endpoint_token(&d.cfg.token, &serial).map_err(to_status)?;
                break;
            }
        }
        Ok(Response::new(EndpointFlowResponse {
            header: Some(ResponseHeader { successful: true }),
            token,
        }))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use ak_platform::net::server::creds::ProcCredentials;

    use super::ensure_callers_socket;

    #[test]
    fn callers_socket() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_str().unwrap();
        let uid = std::fs::metadata(path).unwrap().uid();
        let caller = |uid| ProcCredentials::new(None).with_uid(uid);
        assert!(ensure_callers_socket(path, &caller(Some(uid))).is_ok());
        assert!(ensure_callers_socket(path, &caller(Some(uid + 1))).is_err());
        assert!(ensure_callers_socket(path, &caller(None)).is_err());
        assert!(ensure_callers_socket("/nonexistent/agent.sock", &caller(Some(uid))).is_err());
    }
}
