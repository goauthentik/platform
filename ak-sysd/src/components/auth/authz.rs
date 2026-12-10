use std::time::Duration;

use crate::components::SysdContext;
use crate::util::to_status;
use ak_platform::generated::agent_auth::AuthorizeRequest;
use ak_platform::generated::agent_auth::agent_auth_client::AgentAuthClient;
use ak_platform::generated::sys_auth::{
    InteractiveAuthResult, SystemAuthorizeRequest, SystemAuthorizeResponse,
};
use ak_platform::grpc::ssh::authorize::authorize_sig_payload;
use ak_platform::grpc::ssh::{SSH_AUTHORIZE_SIG_NAMESPACE, SSHTunnel};
use ak_platform::net::server::creds::ProcCredentials;
use rand::Rng;
use ssh_key::{PublicKey, SshSig};
use tonic::{Code, Status};

/// How long the user has to answer the prompt on their machine.
const TUNNEL_TIMEOUT: Duration = Duration::from_secs(120);

pub async fn authorize(
    ctx: &SysdContext,
    caller: Option<ProcCredentials>,
    req: SystemAuthorizeRequest,
) -> Result<SystemAuthorizeResponse, Status> {
    // The answer decides whether sudo grants root, so only ak-pam, which runs as root
    // inside sudo, may ask. Anyone else could only use it to make the user approve
    // something they did not start.
    let caller = caller
        .filter(ProcCredentials::is_privileged)
        .ok_or_else(|| Status::permission_denied("caller is not privileged"))?;

    let session = ctx
        .state
        .sessions()
        .get(&req.session_id)
        .await
        .map_err(to_status)?
        .ok_or_else(|| Status::not_found("session not found"))?;

    let authz_req = req
        .authz
        .ok_or_else(|| Status::invalid_argument("missing authz request"))?;

    // The session id comes from the caller's environment, which the user running sudo
    // controls: the session has to be theirs, or another user's agent would be asked.
    let user = authz_req.context.as_ref().map(|c| c.user.as_str());
    if user != Some(session.username.as_str()) {
        tracing::warn!(
            session_user = session.username,
            requested_user = user,
            "authorize: session belongs to another user"
        );
        return Err(Status::permission_denied("session belongs to another user"));
    }

    let approved = match &session.ssh_public_key {
        Some(key) => {
            let key = PublicKey::from_openssh(key).map_err(to_status)?;
            let sock = req.ssh_auth_sock.ok_or_else(|| {
                Status::failed_precondition("SSH session but no agent socket given")
            })?;
            let uid = real_uid(caller.pid()).map_err(to_status)?;
            authorize_via_tunnel(&sock, uid, &key, authz_req).await?
        }
        None => authorize_local(session.local_socket, authz_req).await?,
    };

    Ok(SystemAuthorizeResponse {
        response: None,
        code: if approved {
            InteractiveAuthResult::PamSuccess as i32
        } else {
            InteractiveAuthResult::PamPermDenied as i32
        },
    })
}

/// A local session's agent registered its socket with us, so its answer is trusted as is.
async fn authorize_local(
    local_socket: Option<String>,
    authz_req: AuthorizeRequest,
) -> Result<bool, Status> {
    let local_socket =
        local_socket.ok_or_else(|| Status::failed_precondition("session has no local socket"))?;
    let channel = ak_platform::grpc::grpc_endpoint(local_socket)
        .await
        .map_err(to_status)?;
    let response = AgentAuthClient::new(channel)
        .authorize(authz_req)
        .await
        .map_err(|e| Status::internal(format!("agent authorize failed: {e}")))?
        .into_inner();
    Ok(response.header.is_some_and(|h| h.successful))
}

/// Asks the agent behind an SSH session's forwarded socket. Whoever runs sudo picks the
/// socket, so only a server running as them is spoken to, and only an approval signed for
/// this exact request, with a fresh nonce, by the key of the certificate the session
/// logged in with counts.
pub(crate) async fn authorize_via_tunnel(
    sock: &str,
    uid: u32,
    key: &PublicKey,
    mut authz_req: AuthorizeRequest,
) -> Result<bool, Status> {
    let mut nonce = vec![0u8; 32];
    rand::rng().fill_bytes(&mut nonce);
    authz_req.nonce = nonce;
    let payload = authorize_sig_payload(&authz_req);

    // Kept apart from the call below, whose PermissionDenied means the user said no.
    let tunnel = SSHTunnel::connect_to_served_by(sock, uid)
        .await
        .map_err(|e| Status::permission_denied(format!("agent socket rejected: {e}")))?;
    let res = tokio::time::timeout(
        TUNNEL_TIMEOUT,
        AgentAuthClient::new(tunnel.service(())).authorize(authz_req),
    )
    .await
    .map_err(|_| Status::deadline_exceeded("agent did not answer in time"))?;

    let res = match res {
        Ok(r) => r.into_inner(),
        // What the agent answers when the user denies.
        Err(s) if s.code() == Code::PermissionDenied => {
            tracing::info!("authorize: denied by agent: {}", s.message());
            return Ok(false);
        }
        Err(s) => return Err(s),
    };
    if !res.header.is_some_and(|h| h.successful) {
        return Ok(false);
    }
    let verified = std::str::from_utf8(&res.signature)
        .ok()
        .and_then(|pem| SshSig::from_pem(pem).ok())
        .is_some_and(|sig| key.verify(SSH_AUTHORIZE_SIG_NAMESPACE, &payload, &sig).is_ok());
    if !verified {
        tracing::warn!("authorize: approval not signed by the session's key");
    }
    Ok(verified)
}

/// The real uid of `pid`: for sudo, the user who ran it, whatever it runs as.
#[cfg(target_os = "linux")]
fn real_uid(pid: i64) -> eyre::Result<u32> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    parse_real_uid(&status).ok_or_else(|| eyre::eyre!("no Uid line for pid {pid}"))
}

/// Only ak-pam on Linux sends SSH sessions here.
#[cfg(not(target_os = "linux"))]
fn real_uid(_pid: i64) -> eyre::Result<u32> {
    eyre::bail!("SSH session authorization is only supported on Linux")
}

/// `Uid:` in `/proc/<pid>/status` lists the real, effective, saved and filesystem uid.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_real_uid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::{Arc, Mutex};

    use ak_platform::generated::agent::ResponseHeader;
    use ak_platform::generated::agent_auth::{
        AuthorizeContext, AuthorizeRequest, AuthorizeResponse,
    };
    use ak_platform::grpc::ssh::authorize::authorize_sig_payload;
    use ak_platform::grpc::ssh::ext::{
        ExtAuthentikAgentTunnelData, ExtAuthentikAgentTunnelResponse,
    };
    use ak_platform::grpc::ssh::{SSH_AUTHORIZE_SIG_NAMESPACE, SSH_EXT_AUTHENTIK_AGENT_TUNNEL};
    use prost::Message;
    use ssh_agent_lib::agent::{Session, listen};
    use ssh_agent_lib::error::AgentError;
    use ssh_agent_lib::proto::{Extension, Unparsed};
    use ssh_key::rand_core::OsRng;
    use ssh_key::{Algorithm, HashAlg, LineEnding, PrivateKey};
    use tonic::Code;

    use super::{authorize_via_tunnel, parse_real_uid};

    /// How the mock agent answers.
    #[derive(Clone, Copy, PartialEq)]
    enum Answer {
        /// Approve and sign what was asked.
        Approve,
        /// Approve, but sign a different command than the one shown.
        SignOtherRequest,
        /// Approve without a signature, like a fake agent would.
        Unsigned,
        /// The user said no.
        Deny,
    }

    /// Stands in for ak-agent behind a forwarded socket.
    #[derive(Clone)]
    struct MockAgent {
        key: Arc<PrivateKey>,
        answer: Answer,
        seen: Arc<Mutex<Vec<AuthorizeRequest>>>,
    }

    impl MockAgent {
        fn answer(&self, mut req: AuthorizeRequest) -> Result<Vec<u8>, AgentError> {
            self.seen
                .lock()
                .map_err(|_| AgentError::Failure)?
                .push(req.clone());
            if self.answer == Answer::SignOtherRequest
                && let Some(ctx) = req.context.as_mut()
            {
                ctx.command = "sudo rm -rf /".into();
            }
            let signature = match self.answer {
                Answer::Unsigned | Answer::Deny => Vec::new(),
                _ => self
                    .key
                    .sign(
                        SSH_AUTHORIZE_SIG_NAMESPACE,
                        HashAlg::Sha512,
                        &authorize_sig_payload(&req),
                    )
                    .and_then(|s| s.to_pem(LineEnding::LF))
                    .map_err(|_| AgentError::Failure)?
                    .into_bytes(),
            };
            Ok(AuthorizeResponse {
                header: Some(ResponseHeader { successful: true }),
                signature,
            }
            .encode_to_vec())
        }
    }

    #[ssh_agent_lib::async_trait]
    impl Session for MockAgent {
        async fn extension(&mut self, ext: Extension) -> Result<Option<Extension>, AgentError> {
            let req = ExtAuthentikAgentTunnelData::deserialize(&ext.details.into_bytes())
                .ok_or(AgentError::Failure)?;
            let res = if req.method != "/agent_auth.AgentAuth/Authorize" {
                ExtAuthentikAgentTunnelResponse::error(
                    req.method,
                    Code::Unimplemented as i32,
                    "unimplemented",
                )
            } else if self.answer == Answer::Deny {
                ExtAuthentikAgentTunnelResponse::error(
                    req.method,
                    Code::PermissionDenied as i32,
                    "user denied",
                )
            } else {
                let authz =
                    AuthorizeRequest::decode(&*req.data).map_err(|_| AgentError::Failure)?;
                ExtAuthentikAgentTunnelResponse::ok(req.method, self.answer(authz)?)
            };
            Ok(Some(Extension {
                name: SSH_EXT_AUTHENTIK_AGENT_TUNNEL.to_string(),
                details: Unparsed::from(res.serialize()),
            }))
        }
    }

    fn new_key() -> Result<Arc<PrivateKey>, Box<dyn Error>> {
        Ok(Arc::new(PrivateKey::random(
            &mut OsRng,
            Algorithm::Ed25519,
        )?))
    }

    fn spawn_agent(
        name: &str,
        key: Arc<PrivateKey>,
        answer: Answer,
    ) -> Result<(String, MockAgent), Box<dyn Error>> {
        let path = std::env::temp_dir()
            .join(format!("ak-sysd-authz-{name}-{}.sock", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path)?;
        let agent = MockAgent {
            key,
            answer,
            seen: Arc::default(),
        };
        let session = agent.clone();
        tokio::spawn(async move { listen(listener, session).await });
        Ok((path, agent))
    }

    fn request() -> AuthorizeRequest {
        AuthorizeRequest {
            service: "sudo".into(),
            uid: "pam-host-user-sudo-".into(),
            context: Some(AuthorizeContext {
                host: "host".into(),
                user: "user".into(),
                command: "sudo apt update".into(),
            }),
            ..Default::default()
        }
    }

    fn own_uid() -> u32 {
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() }
    }

    async fn run(
        name: &str,
        session_key: &PrivateKey,
        agent_key: Arc<PrivateKey>,
        answer: Answer,
    ) -> Result<(bool, MockAgent), Box<dyn Error>> {
        let (path, agent) = spawn_agent(name, agent_key, answer)?;
        let res = authorize_via_tunnel(&path, own_uid(), session_key.public_key(), request()).await;
        let _ = std::fs::remove_file(&path);
        Ok((res?, agent))
    }

    #[tokio::test]
    async fn signed_approval_from_the_sessions_key_is_accepted() -> Result<(), Box<dyn Error>> {
        let key = new_key()?;
        let (ok, agent) = run("ok", &key, Arc::clone(&key), Answer::Approve).await?;
        assert!(ok);
        let seen = agent.seen.lock().map_err(|e| e.to_string())?;
        assert_eq!(
            seen[0].nonce.len(),
            32,
            "every request carries a fresh nonce"
        );
        Ok(())
    }

    #[tokio::test]
    async fn approval_signed_by_another_key_is_rejected() -> Result<(), Box<dyn Error>> {
        let (ok, _) = run("other-key", &*new_key()?, new_key()?, Answer::Approve).await?;
        assert!(!ok);
        Ok(())
    }

    #[tokio::test]
    async fn unsigned_approval_is_rejected() -> Result<(), Box<dyn Error>> {
        let key = new_key()?;
        let (ok, _) = run("unsigned", &key, Arc::clone(&key), Answer::Unsigned).await?;
        assert!(!ok);
        Ok(())
    }

    #[tokio::test]
    async fn approval_signed_for_another_request_is_rejected() -> Result<(), Box<dyn Error>> {
        let key = new_key()?;
        let (ok, _) = run("tampered", &key, Arc::clone(&key), Answer::SignOtherRequest).await?;
        assert!(!ok);
        Ok(())
    }

    #[tokio::test]
    async fn denial_is_not_an_error() -> Result<(), Box<dyn Error>> {
        let key = new_key()?;
        let (ok, _) = run("deny", &key, Arc::clone(&key), Answer::Deny).await?;
        assert!(!ok);
        Ok(())
    }

    #[tokio::test]
    async fn socket_served_by_another_user_is_refused() -> Result<(), Box<dyn Error>> {
        let key = new_key()?;
        let (path, agent) = spawn_agent("other-uid", Arc::clone(&key), Answer::Approve)?;
        let res = authorize_via_tunnel(&path, own_uid() + 1, key.public_key(), request()).await;
        let _ = std::fs::remove_file(&path);
        let err = match res {
            Ok(r) => return Err(format!("talked to a socket served by another uid: {r}").into()),
            Err(e) => e,
        };
        assert_eq!(err.code(), Code::PermissionDenied);
        assert!(
            agent.seen.lock().map_err(|e| e.to_string())?.is_empty(),
            "nothing may be sent before the server's uid is checked"
        );
        Ok(())
    }

    #[test]
    fn real_uid_is_the_first_uid_field() {
        let status = "Name:\tsudo\nUid:\t1000\t0\t0\t0\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_real_uid(status), Some(1000));
        assert_eq!(parse_real_uid("Name:\tsudo\n"), None);
    }
}
