use ak_platform::generated::agent::RequestHeader;
use ak_platform::generated::agent_auth::{AuthorizeContext, AuthorizeRequest};
use ak_platform::generated::sys_auth::SystemAuthorizeRequest;
use ak_platform::generated::sys_auth::system_auth_authorize_client::SystemAuthAuthorizeClient;
use ak_platform::grpc::grpc_request;
use eyre::{Context, Result};
use gethostname::gethostname;
use pam::constants::PamResultCode;
use pam::module::PamHandle;

use crate::auth::interactive::result_to_pam_result;
use crate::dir::check_user_exists;
use crate::pam_env::pam_get_env;
use crate::{ENV_SESSION_ID, username};

const SSH_AUTH_SOCK: &str = "SSH_AUTH_SOCK";

pub fn authenticate_authorize_impl(pamh: &mut PamHandle, service: String) -> Result<PamResultCode> {
    let binding = gethostname();
    let host = match binding.to_str() {
        Some(t) => t.to_string(),
        None => {
            tracing::warn!("failed to get hostname");
            return Ok(PamResultCode::PAM_IGNORE);
        }
    };
    let user = username(pamh).context("Couldn't get username")?;
    // Check if user actually exists in authentik
    check_user_exists(user.clone())?;
    let authz = AuthorizeRequest {
        header: Some(RequestHeader {
            profile: "".to_string(),
        }),
        uid: format!("pam-{host}-{user}-{service}-"),
        service,
        context: Some(AuthorizeContext {
            host,
            user,
            command: own_cmdline(),
        }),
        // ak-sysd sets this when it needs a signed answer.
        nonce: Vec::new(),
    };
    tracing::debug!("authorize request: {authz:?}");
    // Only a hint: the user running sudo controls it, so ak-sysd decides whether to use it
    // and verifies whatever answers there.
    let ssh_auth_sock = lookup_env(pamh, SSH_AUTH_SOCK);

    let Some(session_id) = lookup_env(pamh, ENV_SESSION_ID) else {
        tracing::warn!("Couldn't find session ID");
        return Ok(PamResultCode::PAM_IGNORE);
    };

    let res = grpc_request(async |ch| {
        return Ok(SystemAuthAuthorizeClient::new(ch)
            .authorize(SystemAuthorizeRequest {
                session_id: session_id.clone(),
                authz: Some(authz.clone()),
                ssh_auth_sock: ssh_auth_sock.clone(),
            })
            .await?);
    })
    .context("Failed to authorize")?
    .into_inner();
    Ok(result_to_pam_result(res.code))
}

/// sudo may scrub its own environment before PAM runs, so log what both the
/// process env and the PAM env hold for `key` (visible with the `debug` arg),
/// and fall back to the PAM env when the process env lacks it.
fn lookup_env(pamh: &mut PamHandle, key: &str) -> Option<String> {
    let proc = std::env::var(key);
    let pam = pam_get_env(pamh, key);
    tracing::debug!("env {key}: process={proc:?}, pam={pam:?}");
    proc.ok().or(pam)
}

/// The command line of the process PAM runs in, i.e. `sudo <command>` for sudo.
fn own_cmdline() -> String {
    std::fs::read("/proc/self/cmdline")
        .map(|raw| cmdline_from_proc(&raw))
        .unwrap_or_default()
}

/// `/proc/<pid>/cmdline` is NUL-separated argv with a trailing NUL.
fn cmdline_from_proc(raw: &[u8]) -> String {
    raw.split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::cmdline_from_proc;

    #[test]
    fn cmdline_joins_argv() {
        assert_eq!(cmdline_from_proc(b"sudo\0apt\0update\0"), "sudo apt update");
        assert_eq!(cmdline_from_proc(b""), "");
    }
}
