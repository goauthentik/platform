use std::sync::Arc;

/// Re-exported so both ends of the tunnel name the extension from the same constant.
pub use ak_platform::grpc::ssh::SSH_EXT_AUTHENTIK_AGENT_TUNNEL;
use ak_platform::{
    generated::{
        agent_auth::agent_auth_server::AgentAuthServer,
        agent_cache::agent_cache_server::AgentCacheServer,
        agent_ctrl::agent_ctrl_server::AgentCtrlServer, ping::ping_server::PingServer,
    },
    grpc::{method_caller::MethodCaller, ssh::dispatch::dispatch_tunnel_request},
    net::server::creds::ProcCredentials,
};
use ssh_agent_lib::{error::AgentError, proto::Extension};

use crate::{grpc::AgentGRPCServer, ssh::txn::SSHAgentTransaction};

pub fn build_method_caller(grpc: &Arc<AgentGRPCServer>, creds: ProcCredentials) -> MethodCaller {
    let mut caller = MethodCaller::new(creds);
    caller.add_service(AgentAuthServer::from_arc(Arc::clone(grpc)));
    caller.add_service(AgentCacheServer::from_arc(Arc::clone(grpc)));
    caller.add_service(AgentCtrlServer::from_arc(Arc::clone(grpc)));
    caller.add_service(PingServer::from_arc(Arc::clone(grpc)));
    caller
}

impl SSHAgentTransaction {
    pub(crate) async fn handle_agent_tunnel(
        &self,
        ext: &Extension,
    ) -> Result<Option<Extension>, AgentError> {
        if !self.agent.settings().await.ssh.agent_tunnel.unwrap_or(true) {
            tracing::debug!("agent-tunnel: disabled by settings");
            return Ok(None);
        }
        let grpc = Arc::new(
            AgentGRPCServer::new(Arc::clone(&self.agent)).with_ssh_key(Arc::clone(&self.priv_key)),
        );
        let mut caller = build_method_caller(&grpc, self.creds.clone());

        Ok(Some(
            dispatch_tunnel_request(&mut caller, ext.details.as_ref()).await,
        ))
    }
}
