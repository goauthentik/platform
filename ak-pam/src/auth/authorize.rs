use ak_platform::{
    generated::{
        agent::RequestHeader,
        agent_auth::{AuthorizeContext, AuthorizeRequest},
        sys_auth::{
            SystemAuthorizeRequest, system_auth_authorize_client::SystemAuthAuthorizeClient,
        },
    },
    grpc::{Code, GrpcError, grpc_request},
};
use eyre::{Context as _, Report, Result};
use gethostname::gethostname;
use pam::{constants::PamResultCode, module::PamHandle};

use crate::{
    ENV_SESSION_ID, auth::interactive::result_to_pam_result, dir::check_user_exists,
    pam_env::pam_get_env, username,
};

const SSH_AUTH_SOCK: &str = "SSH_AUTH_SOCK";

pub(crate) fn authenticate_authorize_impl(
    pamh: &mut PamHandle,
    service: String,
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
    let authz = AuthorizeRequest {
        header: Some(RequestHeader {
            profile: String::new(),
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
    tracing::debug!(?authz, "authorize request");
    // Only a hint: whoever runs sudo controls it, ak-sysd verifies what answers there.
    let ssh_auth_sock = lookup_env(pamh, SSH_AUTH_SOCK);

    // Empty when sudo reset its environment; ak-sysd then finds the session from our pid.
    let session_id = lookup_env(pamh, ENV_SESSION_ID).unwrap_or_default();

    let res = grpc_request(async |ch| {
        return Ok(SystemAuthAuthorizeClient::new(ch)
            .authorize(SystemAuthorizeRequest {
                session_id: session_id.clone(),
                authz: Some(authz.clone()),
                ssh_auth_sock: ssh_auth_sock.clone(),
            })
            .await?);
    });
    match res {
        Ok(res) => Ok(result_to_pam_result(res.into_inner().code)),
        // Not logged in through authentik: let the rest of the stack decide.
        Err(GrpcError::Status(s)) if s.code() == Code::NotFound => {
            tracing::debug!(reason = s.message(), "no authentik session");
            Ok(PamResultCode::PAM_IGNORE)
        }
        Err(e) => Err(Report::new(e).wrap_err("Failed to authorize")),
    }
}

/// `key` from the process env, else the PAM env. Logs both (with the `debug` arg) to show
/// what sudo kept of the caller's environment.
fn lookup_env(pamh: &mut PamHandle, key: &str) -> Option<String> {
    // Not `env::var`: sudo hooks getenv() to answer from its reset environment, while
    // `environ`, which `env::vars` walks, still holds the caller's.
    let proc = std::env::vars().find_map(|(k, v)| (k == key).then_some(v));
    let pam = pam_get_env(pamh, key);
    tracing::debug!(key, process = ?proc, pam = ?pam, "env lookup");
    proc.or(pam)
}

/// The command line of the process PAM runs in, i.e. `sudo <command>` for sudo.
fn own_cmdline() -> String {
    std::fs::read("/proc/self/cmdline").map_or_default(|raw| cmdline_from_proc(&raw))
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
