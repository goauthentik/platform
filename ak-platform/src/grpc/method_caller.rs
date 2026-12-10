use std::{collections::HashMap, convert::Infallible};

use bytes::Bytes;
use eyre::{Result, eyre};
use http_body_util::{BodyExt as _, Full};
use tonic::{Code, Status, server::NamedService};
use tower::{ServiceExt as _, util::BoxCloneService};

use crate::net::server::creds::ProcCredentials;

type BoxedSvc =
    BoxCloneService<http::Request<Full<Bytes>>, http::Response<tonic::body::Body>, Infallible>;

/// Routes raw proto bytes to registered tonic services over their HTTP interface,
/// mirroring the Go `MethodCaller` / `grpc.ServiceRegistrar` pattern.
///
/// Services are registered with `add_service` using the same generated server
/// wrappers (`AgentAuthServer::from_arc(...)`) as the real gRPC server, so adding
/// a new method to any service automatically becomes available through the caller
/// without any changes here.
#[derive(Debug)]
pub struct MethodCaller {
    services: HashMap<String, BoxedSvc>,
    creds: ProcCredentials,
}

impl MethodCaller {
    pub fn new(creds: ProcCredentials) -> Self {
        Self {
            services: HashMap::new(),
            creds,
        }
    }

    /// Register a tonic service. Accepts the same generated server wrappers as
    /// `tonic::transport::Server::add_service`.
    pub fn add_service<S>(&mut self, service: S)
    where
        S: NamedService
            + tower::Service<
                http::Request<Full<Bytes>>,
                Response = http::Response<tonic::body::Body>,
                Error = Infallible,
            > + Clone
            + Send
            + 'static,
        S::Future: Send + 'static,
    {
        self.services
            .insert(S::NAME.to_owned(), BoxCloneService::new(service));
    }

    pub fn service_names(&self) -> impl Iterator<Item = &str> {
        self.services.keys().map(String::as_str)
    }

    /// Call a gRPC method by its path (e.g. `/ping.Ping/Ping`).
    /// `data` is the raw serialized proto request (no gRPC framing).
    ///
    /// A non-OK gRPC status is a successful call that returned an error, so it comes
    /// back in the [`MethodResponse`]. The `Err` variant is reserved for the call not
    /// happening at all — unknown service, unroutable path, a body that won't collect.
    #[tracing::instrument]
    pub async fn call(&mut self, method: &str, data: &[u8]) -> Result<MethodResponse> {
        let service_name = parse_service_name(method)?;

        let svc = self
            .services
            .get(service_name)
            .ok_or_else(|| eyre!("unknown service: {service_name}"))?
            .clone();

        // The path goes into a request URI, and a relative path is not a valid URI, so
        // the leading slash is not optional here even though `parse_service_name`
        // tolerates its absence.
        let mut req = http::Request::builder()
            .method("POST")
            .uri(format!("/{}", method.trim_start_matches('/')))
            .header("content-type", "application/grpc+proto")
            .header("te", "trailers")
            .body(Full::new(Bytes::from(grpc_frame(data))))
            .map_err(|e| eyre!("{e}"))?;
        req.extensions_mut().insert(self.creds.clone());

        let resp = svc
            .oneshot(req)
            .await
            .unwrap_or_else(|_: Infallible| unreachable!());

        let (parts, body) = resp.into_parts();
        let collected = body.collect().await.map_err(|e| eyre!("{e}"))?;

        // gRPC status lives in HTTP/2 trailers; fall back to headers for
        // direct (non-transport) calls where they may be merged.
        let status = collected
            .trailers()
            .and_then(Status::from_header_map)
            .or_else(|| Status::from_header_map(&parts.headers));

        if let Some(status) = status.filter(|s| s.code() != Code::Ok) {
            // An error response carries no message frame, so there is nothing to unframe.
            return Ok(MethodResponse {
                status: i32::from(status.code()),
                message: status.message().to_owned(),
                data: Vec::new(),
            });
        }

        Ok(MethodResponse {
            status: i32::from(Code::Ok),
            message: String::new(),
            data: grpc_unframe(&collected.to_bytes())?,
        })
    }
}

/// Outcome of a [`MethodCaller::call`]: the raw serialized proto response, or the gRPC
/// status the handler returned instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodResponse {
    /// gRPC status code, as `tonic::Code as i32`. Zero means OK.
    pub status: i32,
    pub message: String,
    /// Empty whenever `status` is non-zero.
    pub data: Vec<u8>,
}

fn parse_service_name(method: &str) -> Result<&str> {
    let path = method.trim_start_matches('/');
    let end = path
        .rfind('/')
        .ok_or_else(|| eyre!("invalid method path: {method}"))?;
    Ok(&path[..end])
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "gRPC length prefix is u32 by spec; messages never approach 4 GiB"
)]
pub fn grpc_frame(data: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(5 + data.len());
    buf.push(0_u8);
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
    buf
}

pub fn grpc_unframe(data: &[u8]) -> Result<Vec<u8>> {
    let len_bytes: [u8; 4] = data
        .get(1..5)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| eyre!("gRPC response frame too short"))?;
    let msg_len = usize::try_from(u32::from_be_bytes(len_bytes))?;
    data.get(5..5 + msg_len)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| eyre!("gRPC response truncated"))
}

#[cfg(test)]
mod tests {
    use prost::Message;

    use super::*;
    use crate::generated::ping::{
        CapabilitiesResponse, PingResponse,
        ping_server::{Ping, PingServer},
    };

    struct TestPing;

    #[tonic::async_trait]
    impl Ping for TestPing {
        async fn ping(
            &self,
            _req: tonic::Request<()>,
        ) -> std::result::Result<tonic::Response<PingResponse>, tonic::Status> {
            Ok(tonic::Response::new(PingResponse {
                component: "test".into(),
                version: "1.0".into(),
                server_version: "".into(),
            }))
        }

        async fn capabilities(
            &self,
            _req: tonic::Request<()>,
        ) -> std::result::Result<tonic::Response<CapabilitiesResponse>, tonic::Status> {
            Ok(tonic::Response::new(CapabilitiesResponse {
                capabilities: vec![],
            }))
        }
    }

    struct FailingPing;

    #[tonic::async_trait]
    impl Ping for FailingPing {
        async fn ping(
            &self,
            _req: tonic::Request<()>,
        ) -> std::result::Result<tonic::Response<PingResponse>, tonic::Status> {
            Err(tonic::Status::not_found("no such thing"))
        }

        async fn capabilities(
            &self,
            _req: tonic::Request<()>,
        ) -> std::result::Result<tonic::Response<CapabilitiesResponse>, tonic::Status> {
            unimplemented!()
        }
    }

    fn make_caller() -> MethodCaller {
        let mut caller = MethodCaller::new(ProcCredentials::new(None));
        caller.add_service(PingServer::new(TestPing));
        caller
    }

    #[tokio::test]
    async fn call_known_method_returns_decoded_response() {
        let mut caller = make_caller();
        let res = caller.call("/ping.Ping/Ping", &[]).await.unwrap();
        assert_eq!(res.status, 0);
        let resp = PingResponse::decode(&*res.data).unwrap();
        assert_eq!(resp.component, "test");
        assert_eq!(resp.version, "1.0");
    }

    #[tokio::test]
    async fn call_second_method_on_same_service() {
        let mut caller = make_caller();
        let res = caller.call("/ping.Ping/Capabilities", &[]).await.unwrap();
        let resp = CapabilitiesResponse::decode(&*res.data).unwrap();
        assert!(resp.capabilities.is_empty());
    }

    /// Regression: the SSH tunnel used to send the path with its leading slash stripped.
    /// `parse_service_name` accepted that, but the URI built from it did not — the call
    /// failed before reaching the service, and the agent could only answer with an empty
    /// response, which surfaced on the client as "empty tunnel response".
    #[tokio::test]
    async fn call_without_leading_slash_still_routes() {
        let mut caller = make_caller();
        let res = caller.call("ping.Ping/Ping", &[]).await.unwrap();
        assert_eq!(res.status, 0);
        assert_eq!(PingResponse::decode(&*res.data).unwrap().component, "test");
    }

    /// A handler that returns a `Status` is a call that happened and failed, not a
    /// plumbing failure — the code has to survive so the tunnel can forward it.
    #[tokio::test]
    async fn non_ok_status_is_returned_not_raised() {
        let mut caller = MethodCaller::new(ProcCredentials::new(None));
        caller.add_service(PingServer::new(FailingPing));

        let res = caller.call("/ping.Ping/Ping", &[]).await.unwrap();
        assert_eq!(res.status, Code::NotFound as i32);
        assert_eq!(res.message, "no such thing");
        assert!(res.data.is_empty());
    }

    /// tonic answers an unroutable path with `Unimplemented` rather than an error, and
    /// that too has to come back as a status.
    #[tokio::test]
    async fn unknown_method_on_known_service_is_unimplemented() {
        let mut caller = make_caller();
        let res = caller.call("/ping.Ping/Nope", &[]).await.unwrap();
        assert_eq!(res.status, Code::Unimplemented as i32);
    }

    #[tokio::test]
    async fn unknown_service_returns_error() {
        let mut caller = make_caller();
        let err = caller
            .call("/unknown.Service/Method", &[])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unknown service"), "got: {err}");
    }

    #[tokio::test]
    async fn invalid_method_path_returns_error() {
        let mut caller = make_caller();
        let err = caller.call("badpath", &[]).await.unwrap_err();
        assert!(
            err.to_string().contains("invalid method path"),
            "got: {err}"
        );
    }

    #[test]
    fn service_names_contains_registered_service() {
        let caller = make_caller();
        let names: Vec<&str> = caller.service_names().collect();
        assert!(names.contains(&"ping.Ping"), "got: {names:?}");
    }

    // --- grpc_unframe ---

    #[test]
    fn grpc_unframe_valid() {
        let data = [0x00u8, 0x00, 0x00, 0x00, 0x05, 1, 2, 3, 4, 5];
        let result = grpc_unframe(&data).unwrap();
        assert_eq!(result, &[1u8, 2, 3, 4, 5]);
    }

    #[test]
    fn grpc_unframe_empty_payload() {
        let data = [0x00u8, 0x00, 0x00, 0x00, 0x00];
        let result = grpc_unframe(&data).unwrap();
        assert_eq!(result, &[] as &[u8]);
    }

    #[test]
    fn grpc_unframe_too_short() {
        let err = grpc_unframe(&[0x00u8, 0x01, 0x02]).unwrap_err();
        assert!(err.to_string().contains("too short"), "error was: {err}");
    }

    #[test]
    fn grpc_unframe_length_exceeds_buffer() {
        // Header claims 100 bytes, only 3 bytes of payload follow.
        let mut data = vec![0x00u8, 0x00, 0x00, 0x00, 100];
        data.extend_from_slice(&[1u8, 2, 3]);
        let err = grpc_unframe(&data).unwrap_err();
        assert!(err.to_string().contains("truncated"), "error was: {err}");
    }

    // --- grpc_frame ---

    #[test]
    fn grpc_frame_header_bytes() {
        assert_eq!(
            grpc_frame(b"hello"),
            [0x00, 0x00, 0x00, 0x00, 0x05, b'h', b'e', b'l', b'l', b'o']
        );
    }

    #[test]
    fn grpc_frame_empty() {
        assert_eq!(grpc_frame(b""), [0x00, 0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn roundtrip_add_then_strip() {
        let original = b"some proto bytes";
        let framed = grpc_frame(original);
        let stripped = grpc_unframe(&framed).unwrap();
        assert_eq!(stripped, original);
    }
}
