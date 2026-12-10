use ak_platform::{
    generated::session::{
        CloseSessionRequest, OpenSessionRequest, session_manager_client::SessionManagerClient,
    },
    grpc::grpc_request,
};
use eyre::{Context as _, Result};
use pam::{constants::PamResultCode, module::PamHandle};

use crate::{
    ENV_SESSION_ID,
    pam_env::pam_get_env,
    session::{
        session_data::SessionData,
        ssh::{SSH_AUTH_INFO_0, open_session_ssh},
    },
    username,
};

pub(crate) mod session_data;
pub(crate) mod ssh;

pub(crate) fn open_session_impl(pamh: &mut PamHandle) -> Result<PamResultCode> {
    let username = username(pamh)?;
    if let Some(ssh_auth_info) = pam_get_env(pamh, SSH_AUTH_INFO_0) {
        return open_session_ssh(pamh, &username, &ssh_auth_info);
    }

    let Some(sid) = pam_get_env(pamh, ENV_SESSION_ID) else {
        tracing::debug!("failed to get session id");
        return Ok(PamResultCode::PAM_IGNORE);
    };
    let sd = SessionData::read(&sid).context("failed to get session data")?;
    SessionData::delete(&sid).context("failed to delete session data")?;

    let session_info = grpc_request(async |ch| {
        return Ok(SessionManagerClient::new(ch)
            .open_session(OpenSessionRequest {
                session_id: sid.clone(),
                pid: std::process::id(),
                ppid: std::os::unix::process::parent_id(),
                local_socket: sd.local_socket.clone(),
            })
            .await?);
    })
    .context("failed to register session")?
    .into_inner();

    if !session_info.success {
        tracing::warn!("failed to add session");
        return Ok(PamResultCode::PAM_SESSION_ERR);
    }

    Ok(PamResultCode::PAM_SUCCESS)
}

pub(crate) fn close_session_impl(pamh: &mut PamHandle) -> Result<PamResultCode> {
    let Some(sid) = pam_get_env(pamh, ENV_SESSION_ID) else {
        tracing::debug!("failed to get session id");
        return Ok(PamResultCode::PAM_IGNORE);
    };

    let session_info = grpc_request(async |ch| {
        return Ok(SessionManagerClient::new(ch)
            .close_session(CloseSessionRequest {
                session_id: sid.clone(),
                pid: std::process::id(),
            })
            .await?);
    })
    .context("failed to remove session: {e}")?
    .into_inner();

    if !session_info.success {
        tracing::warn!("failed to remove session");
        return Ok(PamResultCode::PAM_SESSION_ERR);
    }

    Ok(PamResultCode::PAM_SUCCESS)
}
