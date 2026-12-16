//! sysd's side of `SystemCtrl.Elevate`, see `ak_platform::client::elevate`.
//!
//! An administrator authenticates in the OS's dialog, and the connection is then
//! elevated for the calls that change the machine, so that the desktop app can join
//! and leave domains without running anything as an administrator.

use ak_platform::{
    generated::sys_ctrl::{ElevateRequest, ElevateResponse},
    net::server::creds::ProcCredentials,
};
use tokio::sync::mpsc;
use tonic::{Request, Status, Streaming};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub(super) type Outbound = mpsc::Sender<Result<ElevateResponse, Status>>;

/// For calls that change the machine: the peer is an administrator, or elevated the
/// connection.
pub(super) fn require_admin<T>(request: &Request<T>) -> Result<(), Status> {
    let creds = request.extensions().get::<ProcCredentials>();
    if creds.is_some_and(|c| c.is_admin() || c.is_elevated()) {
        return Ok(());
    }
    Err(Status::permission_denied(
        "requires an administrator: run as one, or elevate the connection first",
    ))
}

/// Runs the platform's check for `creds`' peer. On success returns the last token to
/// send back with `done`.
pub(super) async fn authenticate(
    creds: &ProcCredentials,
    inbound: Streaming<ElevateRequest>,
    outbound: &Outbound,
) -> Result<Vec<u8>, Status> {
    #[cfg(not(windows))]
    let _ = outbound;
    #[cfg(not(target_os = "linux"))]
    let _ = creds;
    #[cfg(target_os = "linux")]
    return linux::authenticate(creds, inbound).await;
    #[cfg(target_os = "macos")]
    return macos::authenticate(inbound).await;
    #[cfg(windows)]
    return windows::authenticate(inbound, outbound).await;
}

/// The client's next message.
async fn next(inbound: &mut Streaming<ElevateRequest>) -> Result<ElevateRequest, Status> {
    inbound
        .message()
        .await?
        .ok_or_else(|| Status::cancelled("client ended elevation"))
}
