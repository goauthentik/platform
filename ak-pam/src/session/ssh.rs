use ak_platform::{
    generated::session::{CreateSessionRequest, session_manager_client::SessionManagerClient},
    grpc::grpc_request,
};
use eyre::{Context as _, Result};
use pam::{constants::PamResultCode, module::PamHandle};

use crate::{ENV_SESSION_ID, pam_env::pam_put_env};

pub(crate) const SSH_AUTH_INFO_0: &str = "SSH_AUTH_INFO_0";

pub(crate) fn open_session_ssh(
    pamh: &mut PamHandle,
    username: &str,
    ssh_auth: &str,
) -> Result<PamResultCode> {
    let ssh_cert = ssh_auth.strip_prefix("publickey ").unwrap_or(ssh_auth);
    let session_info = grpc_request(async |ch| {
        return Ok(SessionManagerClient::new(ch)
            .create_session(CreateSessionRequest {
                username: username.to_owned(),
                token: None,
                ssh_auth: Some(ssh_cert.to_owned()),
                pid: std::process::id(),
                ppid: std::os::unix::process::parent_id(),
            })
            .await?);
    })
    .context("failed to create session")?
    .into_inner();

    if !session_info.success {
        tracing::warn!("failed to add session");
        return Ok(PamResultCode::PAM_SESSION_ERR);
    }

    pam_put_env(pamh, ENV_SESSION_ID, session_info.session_id.as_str())
        .context("failed to set session_id env")?;

    Ok(PamResultCode::PAM_SUCCESS)
}
