//! A minimal stand-in for `ak-sysd`'s gRPC endpoints, on the same named pipe
//! the real daemon uses.
//!
//! `ak-platform`'s `Config` falls back to that fixed
//! path whenever the production config file is absent, always true on a test
//! machine. Lets the real `credprovider`/`browser-host` binaries run against a
//! deterministic backend with no Docker or authentik server.

use std::sync::{Arc, Mutex};

use ak_platform::{
    generated::{
        ping::{
            CapabilitiesResponse, PingResponse,
            capabilities_response::Capability,
            ping_server::{Ping, PingServer},
        },
        sys_auth::{
            InteractiveAuthAsyncRequest, InteractiveAuthAsyncResponse, InteractiveAuthRequest,
            InteractiveChallenge, NewAccountRequest, NewAccountResponse, SshCertAuthRequest,
            SshCertAuthResponse, TokenAuthRequest, TokenAuthResponse,
            system_auth_interactive_server::{SystemAuthInteractive, SystemAuthInteractiveServer},
            system_auth_token_server::{SystemAuthToken, SystemAuthTokenServer},
        },
    },
    net::server::{SocketPermMode, listen},
    paths::{SysdSocketID, sysd_socket_path},
};
use tonic::{Request, Response, Status};

/// What the mock hands back for a completed sign-in: the URL `browser-host`
/// opens, and the token in its `goauthentik.io://` redirect that `token_auth`
/// is expected to validate.
#[derive(Clone)]
pub struct MockConfig {
    pub interactive_auth_url: String,
    pub header_token: String,
    pub header_token_v2: String,
    pub valid_token: String,
    pub username: String,
}

struct MockPing;

#[tonic::async_trait]
impl Ping for MockPing {
    async fn ping(&self, _request: Request<()>) -> Result<Response<PingResponse>, Status> {
        Ok(Response::new(PingResponse {
            component: "mock-sysd".to_owned(),
            version: "0.0.0".to_owned(),
            server_version: "0.0.0".to_owned(),
        }))
    }

    async fn capabilities(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CapabilitiesResponse>, Status> {
        Ok(Response::new(CapabilitiesResponse {
            capabilities: vec![
                i32::from(Capability::AuthInteractive),
                i32::from(Capability::Debug),
            ],
        }))
    }
}

/// Every login hint `interactive_auth_async` was called with, so a test can
/// assert what the selected tile carried into the sign-in.
pub type ObservedLoginHints = Arc<Mutex<Vec<Option<String>>>>;

struct MockSystemAuthInteractive {
    config: MockConfig,
    login_hints: ObservedLoginHints,
}

#[tonic::async_trait]
impl SystemAuthInteractive for MockSystemAuthInteractive {
    async fn interactive_auth(
        &self,
        _request: Request<InteractiveAuthRequest>,
    ) -> Result<Response<InteractiveChallenge>, Status> {
        Err(Status::unimplemented(
            "not used by credprovider/browser-host",
        ))
    }

    async fn interactive_auth_async(
        &self,
        request: Request<InteractiveAuthAsyncRequest>,
    ) -> Result<Response<InteractiveAuthAsyncResponse>, Status> {
        self.login_hints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(request.into_inner().username);
        Ok(Response::new(InteractiveAuthAsyncResponse {
            url: self.config.interactive_auth_url.clone(),
            header_token: self.config.header_token.clone(),
            header_token_v2: self.config.header_token_v2.clone(),
        }))
    }
}

struct MockSystemAuthToken {
    config: MockConfig,
}

#[tonic::async_trait]
impl SystemAuthToken for MockSystemAuthToken {
    async fn token_auth(
        &self,
        request: Request<TokenAuthRequest>,
    ) -> Result<Response<TokenAuthResponse>, Status> {
        let successful = request.into_inner().token == self.config.valid_token;
        Ok(Response::new(TokenAuthResponse {
            successful,
            token: successful.then(|| ak_platform::generated::agent::Token {
                preferred_username: self.config.username.clone(),
                ..Default::default()
            }),
            session_id: "mock-session".to_owned(),
        }))
    }

    async fn new_account(
        &self,
        _request: Request<NewAccountRequest>,
    ) -> Result<Response<NewAccountResponse>, Status> {
        Err(Status::failed_precondition("creating accounts is off"))
    }

    async fn ssh_cert_auth(
        &self,
        _request: Request<SshCertAuthRequest>,
    ) -> Result<Response<SshCertAuthResponse>, Status> {
        Err(Status::unimplemented(
            "not used by credprovider/browser-host",
        ))
    }
}

/// Returns a handle whose `Drop` stops the server; callers keep it alive for
/// the duration of a test.
pub struct MockSysd {
    task: tokio::task::JoinHandle<()>,
    pub login_hints: ObservedLoginHints,
}

impl Drop for MockSysd {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn start(config: MockConfig) -> eyre::Result<MockSysd> {
    let listener = listen(
        sysd_socket_path(SysdSocketID::Default),
        SocketPermMode::Everyone,
    )
    .await?;

    let login_hints = ObservedLoginHints::default();
    let ping = PingServer::new(MockPing);
    let interactive = SystemAuthInteractiveServer::new(MockSystemAuthInteractive {
        config: config.clone(),
        login_hints: Arc::clone(&login_hints),
    });
    let token = SystemAuthTokenServer::new(MockSystemAuthToken { config });

    let task = tokio::spawn(async move {
        let result = tonic::transport::Server::builder()
            .add_service(ping)
            .add_service(interactive)
            .add_service(token)
            .serve_with_incoming(listener)
            .await;
        if let Err(e) = result {
            log::error!("mock ak-sysd server exited: {e}");
        }
    });

    Ok(MockSysd { task, login_hints })
}
