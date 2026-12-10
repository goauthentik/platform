use ak_platform::{
    generated::{
        agent::RequestHeader,
        agent_auth::AuthorizeRequest,
        sys_auth::{
            SystemAuthorizeRequest, system_auth_authorize_client::SystemAuthAuthorizeClient,
        },
    },
    grpc::grpc_request,
};
use eyre::{Context as _, Result};
use gethostname::gethostname;
use pam::{constants::PamResultCode, module::PamHandle};

use crate::{
    ENV_SESSION_ID,
    auth::{
        interactive::result_to_pam_result,
        ssh::{SSH_AUTH_SOCK, authenticate_authorize_ssh},
    },
    dir::check_user_exists,
    username,
};

pub(crate) fn authenticate_authorize_impl(
    pamh: &mut PamHandle,
    service: &str,
) -> Result<PamResultCode> {
    let binding = gethostname();
    let host = if let Some(t) = binding.to_str() {
        t.to_owned()
    } else {
        tracing::warn!("failed to get hostname");
        return Ok(PamResultCode::PAM_IGNORE);
    };
    let user = username(pamh).context("Couldn't get username")?;
    // Check if user actually exists in authentik
    check_user_exists(&user)?;
    let Some((_, session_id)) = std::env::vars().find(|k| k.0 == ENV_SESSION_ID) else {
        tracing::warn!("Couldn't find session ID");
        return Ok(PamResultCode::PAM_IGNORE);
    };

    if let Some((_, ssh)) = std::env::vars().find(|k| k.0 == SSH_AUTH_SOCK) {
        return authenticate_authorize_ssh(ssh, service, &host, &user, &session_id);
    }

    let res = grpc_request(async |ch| {
        return Ok(SystemAuthAuthorizeClient::new(ch)
            .authorize(SystemAuthorizeRequest {
                session_id: session_id.clone(),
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
