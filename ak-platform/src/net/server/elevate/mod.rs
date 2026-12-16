//! The server side of `SystemCtrl.Elevate`, see [`crate::client::elevate`].
//!
//! An administrator authenticates in the OS's dialog, and the connection is then
//! elevated for the calls that change the machine, so that the desktop app can join
//! and leave domains without running anything as an administrator.

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Status, Streaming};

use crate::{
    generated::sys_ctrl::{ElevateRequest, ElevateResponse},
    net::server::creds::ProcCredentials,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub type Outbound = mpsc::Sender<Result<ElevateResponse, Status>>;

/// What `SystemCtrl.Elevate` answers with.
pub type ElevateStream = ReceiverStream<Result<ElevateResponse, Status>>;

/// For calls that change the machine: the peer is an administrator, or elevated the
/// connection.
pub fn require_admin<T>(request: &Request<T>) -> Result<(), Status> {
    let creds = request.extensions().get::<ProcCredentials>();
    if creds.is_some_and(|c| c.is_admin() || c.is_elevated()) {
        return Ok(());
    }
    Err(Status::permission_denied(
        "requires an administrator: run as one, or elevate the connection first",
    ))
}

/// Serves `SystemCtrl.Elevate` with `check`, [`authenticate`] for the platform's.
///
/// On success the connection is elevated before the client is told, so its next call
/// already is.
pub fn serve<F, Fut>(
    request: Request<Streaming<ElevateRequest>>,
    check: F,
) -> Result<ElevateStream, Status>
where
    F: FnOnce(ProcCredentials, ElevateRequest, Streaming<ElevateRequest>, Outbound) -> Fut
        + Send
        + 'static,
    Fut: Future<Output = Result<Vec<u8>, Status>> + Send,
{
    let creds = request
        .extensions()
        .get::<ProcCredentials>()
        .cloned()
        .ok_or_else(|| Status::permission_denied("can't identify the calling process"))?;
    let mut inbound = request.into_inner();
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        let res = async {
            let first = next(&mut inbound).await?;
            check_prompt(&first.prompt)?;
            check(creds.clone(), first, inbound, tx.clone()).await
        }
        .await;
        let res = match res {
            Ok(token) => {
                creds.mark_elevated();
                tracing::info!(pid = creds.pid(), "elevated ctrl connection");
                Ok(ElevateResponse { token, done: true })
            }
            Err(status) => {
                tracing::info!(
                    pid = creds.pid(),
                    reason = status.message(),
                    "elevation refused"
                );
                Err(status)
            }
        };
        let _ = tx.send(res).await;
    });
    Ok(ReceiverStream::new(rx))
}

/// The platform's check for `creds`' peer, for [`serve`]. On success returns the last
/// token to send back with `done`.
pub async fn authenticate(
    creds: ProcCredentials,
    first: ElevateRequest,
    inbound: Streaming<ElevateRequest>,
    outbound: Outbound,
) -> Result<Vec<u8>, Status> {
    #[cfg(not(windows))]
    let _ = (outbound, inbound);
    #[cfg(not(target_os = "linux"))]
    let _ = creds;
    #[cfg(target_os = "linux")]
    return linux::authenticate(&creds, first).await;
    #[cfg(target_os = "macos")]
    return macos::authenticate(first).await;
    #[cfg(windows)]
    return windows::authenticate(first, inbound, &outbound).await;
}

/// Longest prompt we pass on, in characters.
const MAX_PROMPT: usize = 512;

/// The client picks the text an administrator approves, so keep it to a few plain
/// lines.
fn check_prompt(prompt: &str) -> Result<(), Status> {
    if prompt.chars().count() > MAX_PROMPT {
        return Err(Status::invalid_argument("prompt is too long"));
    }
    if prompt.chars().any(|c| c.is_control() && c != '\n') {
        return Err(Status::invalid_argument(
            "prompt contains control characters",
        ));
    }
    Ok(())
}

/// The client's next message.
async fn next(inbound: &mut Streaming<ElevateRequest>) -> Result<ElevateRequest, Status> {
    inbound
        .message()
        .await?
        .ok_or_else(|| Status::cancelled("client ended elevation"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_is_checked() {
        assert!(check_prompt("").is_ok());
        assert!(check_prompt("Approve joining \"corp\".\nSecond line").is_ok());
        assert!(check_prompt("tab\there").is_err());
        assert!(check_prompt("nul\0").is_err());
        assert!(check_prompt(&"x".repeat(MAX_PROMPT + 1)).is_err());
    }
}
