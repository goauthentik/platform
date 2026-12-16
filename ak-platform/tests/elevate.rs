//! Elevating a ctrl connection against a mock sysd, on every platform.
//!
//! Everything but the OS's check is real: the socket (a named pipe on Windows), the
//! peer credentials, [`elevate::serve`], the client's exchange, and that only the
//! elevated connection is. A two-round mock [`Mechanism`] with a shared secret stands
//! in for polkit, Authorization Services and SSPI, which would show a dialog.

use std::sync::{Arc, Mutex};

use ak_platform::{
    client::elevate::{Mechanism, elevate_with},
    generated::sys_ctrl::{
        Domain, DomainEnrollRequest, DomainEnrollResponse, DomainListResponse, ElevateRequest,
        ElevateResponse, TroubleshootInspectResponse,
        system_ctrl_client::SystemCtrlClient,
        system_ctrl_server::{SystemCtrl, SystemCtrlServer},
    },
    grpc::grpc_endpoint,
    net::server::{
        SocketPermMode,
        creds::ProcCredentials,
        elevate::{self, ElevateStream, Outbound},
        listen,
    },
    string::PlatformString,
};
use tonic::{Code, Request, Response, Status, Streaming, transport::Channel};

const SECRET: &[u8] = b"open sesame";

/// sysd with one call that needs elevating, and the mock check.
#[derive(Default)]
struct MockSysd {
    /// The prompt of every elevation attempt that got to the check.
    prompts: Arc<Mutex<Vec<String>>>,
}

/// The server's half of the mock handshake: a challenge, then the secret.
async fn check(
    _creds: ProcCredentials,
    first: ElevateRequest,
    mut inbound: Streaming<ElevateRequest>,
    outbound: Outbound,
) -> Result<Vec<u8>, Status> {
    if first.token != b"hello" {
        return Err(Status::invalid_argument("expected hello"));
    }
    outbound
        .send(Ok(ElevateResponse {
            token: b"challenge".to_vec(),
            done: false,
        }))
        .await
        .map_err(|_| Status::cancelled("client left"))?;
    let answer = inbound
        .message()
        .await?
        .ok_or_else(|| Status::cancelled("client left"))?;
    if answer.token != SECRET {
        return Err(Status::permission_denied("wrong secret"));
    }
    Ok(b"welcome".to_vec())
}

#[tonic::async_trait]
impl SystemCtrl for MockSysd {
    type ElevateStream = ElevateStream;

    async fn domain_list(&self, _: Request<()>) -> Result<Response<DomainListResponse>, Status> {
        Err(Status::unimplemented("mock"))
    }

    async fn domain_enroll(
        &self,
        _: Request<DomainEnrollRequest>,
    ) -> Result<Response<DomainEnrollResponse>, Status> {
        Err(Status::unimplemented("mock"))
    }

    /// Needs the connection elevated. Unlike `require_admin` it doesn't also let
    /// administrators through, as CI's Windows runners run the tests as one.
    async fn domain_unenroll(&self, request: Request<Domain>) -> Result<Response<()>, Status> {
        let creds = request
            .extensions()
            .get::<ProcCredentials>()
            .ok_or_else(|| Status::internal("no peer credentials"))?;
        if !creds.is_elevated() {
            return Err(Status::permission_denied("not elevated"));
        }
        Ok(Response::new(()))
    }

    async fn troubleshoot_inspect(
        &self,
        _: Request<()>,
    ) -> Result<Response<TroubleshootInspectResponse>, Status> {
        Err(Status::unimplemented("mock"))
    }

    async fn elevate(
        &self,
        request: Request<Streaming<ElevateRequest>>,
    ) -> Result<Response<Self::ElevateStream>, Status> {
        let prompts = Arc::clone(&self.prompts);
        let stream = elevate::serve(request, move |creds, first, inbound, outbound| {
            prompts
                .lock()
                .expect("prompts lock")
                .push(first.prompt.clone());
            check(creds, first, inbound, outbound)
        })?;
        Ok(Response::new(stream))
    }
}

/// The client's half of the mock handshake.
struct MockClient {
    secret: &'static [u8],
}

impl Mechanism for MockClient {
    fn step(&mut self, input: Option<&[u8]>) -> eyre::Result<(Vec<u8>, bool)> {
        match input {
            None => Ok((b"hello".to_vec(), true)),
            Some(b"challenge") => Ok((self.secret.to_vec(), false)),
            Some(other) => eyre::bail!("unexpected token {other:?}"),
        }
    }
}

/// A fresh connection to `path`.
async fn connect(path: &str) -> SystemCtrlClient<Channel> {
    SystemCtrlClient::new(grpc_endpoint(path.to_owned()).await.expect("connect"))
}

async fn unenroll(ctrl: &mut SystemCtrlClient<Channel>) -> Result<(), Status> {
    ctrl.domain_unenroll(Domain::default()).await.map(|_| ())
}

async fn try_elevate(
    ctrl: &SystemCtrlClient<Channel>,
    prompt: &str,
    secret: &'static [u8],
) -> eyre::Result<()> {
    elevate_with(ctrl, prompt.to_owned(), move || Ok(MockClient { secret })).await
}

#[tokio::test(flavor = "multi_thread")]
async fn elevates_only_the_connection() {
    #[cfg(unix)]
    let dir = tempfile::tempdir().expect("tempdir");
    #[cfg(unix)]
    let path = dir.path().join("ctrl.sock").to_string_lossy().into_owned();
    #[cfg(windows)]
    let path = format!(r"\\.\pipe\authentik\test-elevate-{}", std::process::id());

    let sysd = MockSysd::default();
    let prompts = Arc::clone(&sysd.prompts);
    let listener = listen(
        PlatformString::new_with_default(&path),
        SocketPermMode::Owner,
    )
    .await
    .expect("listen");
    let server = tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(SystemCtrlServer::new(sysd))
            .serve_with_incoming(listener),
    );

    let mut ctrl = connect(&path).await;
    let denied = unenroll(&mut ctrl)
        .await
        .expect_err("allowed before elevating");
    assert_eq!(denied.code(), Code::PermissionDenied);

    // A wrong secret is refused, and the connection stays as it was.
    let err = try_elevate(&ctrl, "Approve the test.", b"wrong")
        .await
        .expect_err("elevated with the wrong secret");
    assert!(format!("{err:#}").contains("wrong secret"), "{err:#}");
    unenroll(&mut ctrl)
        .await
        .expect_err("allowed after a refused elevation");

    // A prompt sysd won't show is refused before the check runs.
    let err = try_elevate(&ctrl, "Approve\tthe test.", SECRET)
        .await
        .expect_err("elevated with a control character in the prompt");
    assert!(format!("{err:#}").contains("control characters"), "{err:#}");

    try_elevate(&ctrl, "Approve the test.", SECRET)
        .await
        .expect("elevate");
    unenroll(&mut ctrl).await.expect("allowed once elevated");
    // And for every call after, on that connection.
    unenroll(&mut ctrl).await.expect("allowed once elevated");
    assert_eq!(
        *prompts.lock().expect("prompts lock"),
        ["Approve the test.", "Approve the test."],
    );

    // Another connection from the same process isn't elevated.
    let mut other = connect(&path).await;
    let denied = unenroll(&mut other)
        .await
        .expect_err("another connection was elevated too");
    assert_eq!(denied.code(), Code::PermissionDenied);

    server.abort();
}
