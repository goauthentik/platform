use signature::Signer as _;
use ssh_agent_lib::{
    agent::Session,
    error::AgentError,
    proto::{Extension, Identity, PublicCredential, SignRequest},
    ssh_key::Signature,
};

use crate::ssh::{
    ext_ak::SSH_EXT_AUTHENTIK_AGENT_TUNNEL, ext_session_bind::EXT_OPENSSH_SESSION_BIND,
    txn::SSHAgentTransaction,
};

#[ssh_agent_lib::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Session for SSHAgentTransaction {
    async fn request_identities(&mut self) -> Result<Vec<Identity>, AgentError> {
        tracing::trace!("ssh-agent: request_identities()");
        if let Some(mut fallback) = self.fallback_agent().await {
            return fallback.request_identities().await;
        }
        match self.ensure_cert().await {
            Some(cert) => {
                let comment = cert.key_id().to_owned();
                Ok(vec![Identity {
                    credential: PublicCredential::Cert(Box::new((*cert).clone())),
                    comment,
                }])
            }
            None => Ok(vec![]),
        }
    }

    async fn sign(&mut self, request: SignRequest) -> Result<Signature, AgentError> {
        tracing::trace!("ssh-agent: sign()");
        self.check_session_bound(&request.data)?;
        if let Some(mut fallback) = self.fallback_agent().await {
            return fallback.sign(request).await;
        }
        // Attempt cert load (may trigger user authorization prompt).
        // Signing proceeds regardless of cert state, matching Go behavior.
        self.ensure_cert().await;
        self.priv_key
            .try_sign(&request.data)
            .map_err(AgentError::other)
    }

    async fn extension(&mut self, extension: Extension) -> Result<Option<Extension>, AgentError> {
        tracing::trace!("ssh-agent: extension({})", extension.name);
        match extension.name.as_str() {
            EXT_OPENSSH_SESSION_BIND => self.handle_session_bind(&extension),
            SSH_EXT_AUTHENTIK_AGENT_TUNNEL => self.handle_agent_tunnel(&extension).await,
            _ => Ok(None),
        }
    }
}
