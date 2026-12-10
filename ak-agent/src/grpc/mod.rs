use ak_platform::generated::agent::RequestHeader;
use ak_platform::grpc::log::TraceLayer;
use ak_platform_authz::PromptAccount;
use sentry_tower::{NewSentryLayer, SentryHttpLayer};
use std::sync::Arc;
use tonic::Status;

use crate::Agent;
use crate::config::ConfigV1Profile;
use ak_platform::generated::agent_cache::agent_cache_server::AgentCacheServer;
use ak_platform::generated::agent_ctrl::agent_ctrl_server::AgentCtrlServer;
use ak_platform::generated::ping::ping_server::PingServer;
use ak_platform::{
    generated::agent_auth::agent_auth_server::AgentAuthServer,
    net::server::{SocketPermMode, listen},
    paths::{AgentSocketID, agent_socket_path},
};
use eyre::Result;
use tonic::transport::Server;

pub mod agent_auth;
pub mod agent_cache;
pub mod agent_ctrl;
pub mod ping;

pub struct AgentGRPCServer {
    agent: Arc<Agent>,
    /// The SSH key of the agent connection a tunnelled request came in on, which signs
    /// approvals ak-sysd asks for with a nonce. `None` outside the tunnel.
    ssh_key: Option<Arc<ssh_key::PrivateKey>>,
}

impl AgentGRPCServer {
    pub async fn new(agent: Arc<Agent>) -> Result<AgentGRPCServer> {
        Ok(AgentGRPCServer {
            agent,
            ssh_key: None,
        })
    }

    /// For requests from an SSH agent tunnel, see [`AgentGRPCServer::ssh_key`].
    pub fn with_ssh_key(mut self, key: Arc<ssh_key::PrivateKey>) -> Self {
        self.ssh_key = Some(key);
        self
    }

    pub async fn start(self) -> Result<()> {
        let listener = match listen(
            agent_socket_path(AgentSocketID::Default)?,
            SocketPermMode::Owner,
        )
        .await
        {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("failed to listen: {e:?}");
                return Err(e);
            }
        };
        let shared = Arc::new(self);
        Ok(Server::builder()
            .layer(NewSentryLayer::new_from_top())
            .layer(SentryHttpLayer::new().enable_transaction())
            .layer(TraceLayer::new())
            .add_service(AgentAuthServer::from_arc(Arc::clone(&shared)))
            .add_service(AgentCacheServer::from_arc(Arc::clone(&shared)))
            .add_service(AgentCtrlServer::from_arc(Arc::clone(&shared)))
            .add_service(PingServer::from_arc(Arc::clone(&shared)))
            .serve_with_incoming(listener)
            .await?)
    }

    /// The account of the profile a request names, for its authorization prompt.
    pub async fn prompt_account(&self, header: Option<&RequestHeader>) -> Option<PromptAccount> {
        self.agent.prompt_account(&header?.profile).await
    }

    pub async fn profile_for_request(
        &self,
        header: Option<RequestHeader>,
    ) -> std::result::Result<ConfigV1Profile, Status> {
        let read = self.agent.cfg.read().await;
        let h = match header {
            Some(h) => h,
            None => return Err(Status::invalid_argument("no request header")),
        };
        let profile = match read.profiles.get(&h.profile) {
            Some(p) => p.clone(),
            None => return Err(Status::not_found("profile not found")),
        };
        read.settings
            .effective()
            .profile_management
            .check_dpop(profile.dpop_enabled())
            .map_err(|e| Status::permission_denied(e.to_string()))?;
        Ok(profile)
    }
}
