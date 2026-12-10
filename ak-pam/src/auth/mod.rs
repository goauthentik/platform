use std::ffi::CString;

use ak_platform::grpc::Bridge;
use eyre::{Context as _, Result};
use pam::{
    constants::PamResultCode,
    conv::Conv,
    items::{AuthTok, Item as _},
    module::PamHandle,
};

use crate::{
    ENV_SESSION_ID, auth::interactive::auth_interactive, dir::check_user_exists,
    pam_env::pam_put_env, session::session_data::SessionData, username,
};

pub(crate) mod authorize;
pub(crate) mod fido;
pub(crate) mod interactive;
pub(crate) mod ssh;

pub(crate) fn authenticate_impl(pamh: &mut PamHandle) -> Result<PamResultCode> {
    let username = username(pamh)?;
    tracing::debug!("got username: '{username}'");
    // Check if user actually exists in authentik
    check_user_exists(&username)?;
    let conv = match pamh.get_item::<Conv>() {
        Ok(Some(conv)) => conv,
        Ok(None) => {
            unreachable!("No conv available");
        }
        Err(err) => {
            tracing::debug!("Couldn't get pam_conv");
            return Ok(err);
        }
    };
    tracing::debug!("Started conv");

    let session_data = SessionData {
        username: username.clone(),
        local_socket: String::new(),
    };

    let bridge = match Bridge::new() {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("Failed to get runtime {}", e);
            return Ok(PamResultCode::PAM_ABORT);
        }
    };

    tracing::debug!("Interactive authentication");
    let (int_res, password) = match auth_interactive(&username, &conv, &bridge) {
        Ok(ss) => ss,
        Err(code) => return Ok(code),
    };
    if let Some(password) = password {
        // Lets later modules (e.g. pam_gnome_keyring) unlock with the same password.
        let password = CString::new(password).context("password contains NUL")?;
        #[expect(
            unsafe_code,
            reason = "pam-bindings exposes AuthTok only through a raw pointer"
        )]
        // SAFETY: pam_set_item copies the string, so it only has to outlive the call.
        let item = unsafe { AuthTok::from_raw(password.as_ptr()) };
        if let Err(e) = pamh.set_item_str(item) {
            tracing::warn!("failed to set PAM_AUTHTOK: {e:?}");
        }
    }
    let session_id: String = int_res.session_id;
    if !session_data.local_socket.is_empty() {
        pam_put_env(
            pamh,
            "AUTHENTIK_CLI_SOCKET",
            session_data.local_socket.as_str(),
        )
        .context("Failed to set env")?;
    }
    session_data
        .write(&session_id)
        .context("failed to write session data")?;
    pam_put_env(pamh, ENV_SESSION_ID, session_id.as_str())
        .context("failed to set session_id env")?;
    Ok(PamResultCode::PAM_SUCCESS)
}
