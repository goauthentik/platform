use std::{
    error::Error,
    fmt::{Display, Formatter},
    io::ErrorKind,
    time::Duration,
};

use base64::{Engine as _, prelude::BASE64_STANDARD};
use eyre::{Report, Result, bail};
use tokio::runtime::{Builder, Runtime};
use tonic::transport::{Channel, Endpoint, Uri};
use tower::service_fn;

use crate::{
    config::Config, generated::agent::ResponseHeader, grpc::ssh::SSHService, net,
    string::PlatformString,
};

pub mod log;
pub mod method_caller;
pub mod ssh;

pub use tonic::{Code, Status};

pub type GrpcResult<T> = std::result::Result<T, GrpcError>;

#[derive(Debug)]
pub enum GrpcError {
    Status(Status),
    Transport(tonic::transport::Error, String),
    SocketNotFound(),
    Other(Report),
}

impl Display for GrpcError {
    fn fmt(&self, f: &mut Formatter) -> std::fmt::Result {
        match self {
            Self::Status(s) => s.fmt(f),
            Self::Transport(error, path) => {
                write!(f, "error connecting to {path}: {error:?}")
            }
            Self::SocketNotFound() => write!(f, "socket not found"),
            Self::Other(report) => report.fmt(f),
        }
    }
}
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Error for GrpcError {}

impl From<Status> for GrpcError {
    fn from(value: Status) -> Self {
        Self::Status(value)
    }
}

impl GrpcError {
    /// Whether a failed dial means "there is no socket at that path".
    ///
    /// `tonic::transport::Error` holds the connector's `io::Error` down its
    /// `source()` chain rather than exposing it directly, so the ENOENT is only
    /// visible by walking it.
    fn socket_missing(e: &tonic::transport::Error) -> bool {
        let mut cur: Option<&(dyn Error + 'static)> = Some(e);
        while let Some(err) = cur {
            if let Some(io_err) = err.downcast_ref::<std::io::Error>() {
                return io_err.kind() == ErrorKind::NotFound;
            }
            cur = err.source();
        }
        false
    }

    /// Classifies a failed dial, keeping `path` for the error message.
    ///
    /// Prefer this over `From<tonic::transport::Error>` wherever the path is
    /// known — the `From` impl has to leave it blank.
    fn from_dial(e: tonic::transport::Error, path: String) -> Self {
        if Self::socket_missing(&e) {
            Self::SocketNotFound()
        } else {
            Self::Transport(e, path)
        }
    }
}

/// Dummy endpoint to satisfy `Endpoint::from()`'s type requirements — every
/// connector in this crate ignores the URI tonic hands it and dials its own
/// transport instead (a unix socket, a named pipe, or an elevated relay; see
/// [`crate::net::elevate`]).
pub(crate) fn dummy_endpoint() -> Result<Endpoint> {
    let u = Uri::builder()
        .scheme("http")
        .authority(":123")
        .path_and_query("/")
        .build()?;
    Ok(Endpoint::from(u))
}

pub async fn grpc_endpoint(path: String) -> GrpcResult<Channel> {
    let endpoint = dummy_endpoint().map_err(GrpcError::Other)?;
    let channel = grpc_dial(endpoint, path.clone())
        .await
        .map_err(|e| GrpcError::from_dial(e, path))?;
    Ok(channel)
}

async fn grpc_dial(
    ep: Endpoint,
    socket_path: String,
) -> std::result::Result<Channel, tonic::transport::Error> {
    return ep
        .connect_with_connector(service_fn(move |_p: Uri| {
            let path = socket_path.clone();
            async move {
                tracing::debug!(path = path, "Connecting to GRPC socket");
                net::client::connect(PlatformString::new_with_default(&path)).await
            }
        }))
        .await;
}

pub fn grpc_request<T, F: Future<Output = GrpcResult<T>>, C: Fn(Channel) -> F>(
    future: C,
) -> GrpcResult<T> {
    let config = Config::get();

    grpc_request_path(config.socket_default.for_current(), future)
}

pub fn grpc_request_path<T, F: Future<Output = GrpcResult<T>>, C: Fn(Channel) -> F>(
    path: String,
    future: C,
) -> GrpcResult<T> {
    let rt = Builder::new_current_thread()
        .thread_name("ak-grpc")
        .enable_all()
        .build()
        .map_err(|e| GrpcError::Other(e.into()))?;

    rt.block_on(async {
        let channel = grpc_endpoint(path).await?;
        future(channel).await
    })
}

/// Like [`grpc_request`], but fails with `DeadlineExceeded` if connecting and
/// the request together take longer than `timeout`.
pub fn grpc_request_timeout<T, F: Future<Output = GrpcResult<T>>, C: Fn(Channel) -> F>(
    timeout: Duration,
    future: C,
) -> GrpcResult<T> {
    let path = Config::get().socket_default.for_current();
    let rt = Builder::new_current_thread()
        .thread_name("ak-grpc")
        .enable_all()
        .build()
        .map_err(|e| GrpcError::Other(e.into()))?;

    rt.block_on(async {
        tokio::time::timeout(timeout, async {
            let channel = grpc_endpoint(path).await?;
            future(channel).await
        })
        .await
        .map_err(|_| Status::deadline_exceeded("request timed out"))?
    })
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "public API, callers pass owned String"
)]
pub fn grpc_request_tunnel<T, F: Future<Output = GrpcResult<T>>, C: Fn(SSHService) -> F>(
    path: String,
    future: C,
) -> GrpcResult<T> {
    let rt = Builder::new_current_thread()
        .thread_name("ak-grpc-tunnel")
        .enable_all()
        .build()
        .map_err(|e| GrpcError::Other(e.into()))?;

    rt.block_on(async {
        let sock = ssh::SSHTunnel::connect_to(&path)
            .await
            .map_err(GrpcError::Other)?;
        future(sock.service(())).await
    })
}

pub trait SysdBridge {
    fn grpc_request<T, F: Future<Output = GrpcResult<T>>>(
        &self,
        future: impl Fn(Channel) -> F,
    ) -> GrpcResult<T>;
    fn grpc_request_path<T, F: Future<Output = GrpcResult<T>>>(
        &self,
        path: String,
        future: impl Fn(Channel) -> F,
    ) -> GrpcResult<T>;
}

pub struct Bridge {
    rt: Runtime,
}

impl Bridge {
    pub fn new() -> Result<Self> {
        let rt = Builder::new_current_thread()
            .thread_name("ak-grpc")
            .enable_all()
            .build()?;
        Ok(Self { rt })
    }
}

impl SysdBridge for Bridge {
    fn grpc_request<T, F: Future<Output = GrpcResult<T>>>(
        &self,
        future: impl Fn(Channel) -> F,
    ) -> GrpcResult<T> {
        let config = Config::get();

        self.grpc_request_path(config.socket_default.for_current(), future)
    }

    fn grpc_request_path<T, F: Future<Output = GrpcResult<T>>>(
        &self,
        path: String,
        future: impl Fn(Channel) -> F,
    ) -> GrpcResult<T> {
        self.rt.block_on(async {
            tracing::debug!("creating grpc client");
            let channel = grpc_endpoint(path).await?;
            match future(channel).await {
                Ok(t) => Ok(t),
                Err(e) => Err(e),
            }
        })
    }
}

pub fn decode_pb<T: ::prost::Message + Default>(token: String) -> Result<T> {
    let raw = BASE64_STANDARD.decode(token)?;
    let msg = T::decode(&*raw)?;
    Ok(msg)
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "public API, callers pass owned messages"
)]
pub fn encode_pb<T: ::prost::Message>(msg: T) -> Result<String> {
    let raw = msg.encode_to_vec();
    Ok(BASE64_STANDARD.encode(raw))
}

pub fn assert_response_valid(header: Option<ResponseHeader>) -> Result<()> {
    if let Some(header) = header
        && !header.successful
    {
        bail!("unsuccessful request");
    }
    Ok(())
}
