use ak_platform::generated::{
    agent_auth::agent_auth_client::AgentAuthClient,
    sys_auth::{InteractiveAuthResult, SystemAuthorizeRequest, SystemAuthorizeResponse},
};
use tonic::Status;

use crate::{components::SysdContext, util::to_status};

pub(super) async fn authorize(
    ctx: &SysdContext,
    req: SystemAuthorizeRequest,
) -> Result<SystemAuthorizeResponse, Status> {
    let session = ctx
        .state
        .sessions()
        .get(&req.session_id)
        .await
        .map_err(to_status)?
        .ok_or_else(|| Status::not_found("session not found"))?;

    let local_socket = session
        .local_socket
        .ok_or_else(|| Status::failed_precondition("session has no local socket"))?;

    let authz_req = req
        .authz
        .ok_or_else(|| Status::invalid_argument("missing authz request"))?;

    let channel = ak_platform::grpc::grpc_endpoint(local_socket)
        .await
        .map_err(to_status)?;
    let mut client = AgentAuthClient::new(channel);
    let response = client
        .authorize(authz_req)
        .await
        .map_err(|e| Status::internal(format!("agent authorize failed: {e}")))?
        .into_inner();

    let successful = response.header.is_some_and(|h| h.successful);
    Ok(SystemAuthorizeResponse {
        response: Some(response),
        code: if successful {
            i32::from(InteractiveAuthResult::PamSuccess)
        } else {
            i32::from(InteractiveAuthResult::PamPermDenied)
        },
    })
}
