use ak_platform::{
    generated::{
        agent::RequestHeader,
        agent_auth::AuthorizeRequest,
        sys_auth::{
            SystemAuthorizeRequest, system_auth_authorize_client::SystemAuthAuthorizeClient,
        },
    },
    grpc::grpc_request_tunnel,
};
use eyre::{Context as _, Result};
use pam::constants::PamResultCode;

use crate::auth::interactive::result_to_pam_result;

pub(crate) const SSH_AUTH_SOCK: &str = "SSH_AUTH_SOCK";

pub(crate) fn authenticate_authorize_ssh(
    sock_path: String,
    service: &str,
    host: &str,
    user: &str,
    session_id: &str,
) -> Result<PamResultCode> {
    let res = grpc_request_tunnel(sock_path, async |ch| {
        return Ok(SystemAuthAuthorizeClient::new(ch)
            .authorize(SystemAuthorizeRequest {
                session_id: session_id.to_owned(),
                authz: Some(AuthorizeRequest {
                    header: Some(RequestHeader {
                        profile: String::new(),
                    }),
                    uid: format!("pam-{host}-{user}-{service}-"),
                    service: service.to_owned(),
                }),
            })
            .await?);
    })
    .context("Failed to authorize")?
    .into_inner();
    Ok(result_to_pam_result(res.code))
}
