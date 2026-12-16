//! Client side of `SystemCtrl.Elevate`.
//!
//! Lets an administrator authenticate in the OS's own dialog, so sysd elevates the
//! connection for `DomainEnroll` and `DomainUnenroll`. Only the channel it ran on is
//! elevated, so use the same client for those calls.
//!
//! - Linux: sysd asks polkit, whose agent shows the dialog.
//! - macOS: sysd authorizes [`RIGHT`] on an authorization we hand it, which shows the dialog in our
//!   session.
//! - Windows: we show the credential dialog and authenticate the account to sysd with Negotiate
//!   (SSPI), so sysd never sees the password.

use eyre::{Result, bail};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Code, Response, Status, Streaming, transport::Channel};

use crate::{
    client::sysd::Client,
    generated::sys_ctrl::{ElevateRequest, ElevateResponse, system_ctrl_client::SystemCtrlClient},
    paths::SysdSocketID,
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
/// Shared with sysd's side of the handshake.
#[cfg(windows)]
pub mod win;

/// The macOS authorization right, and polkit action, that elevation requires.
pub const RIGHT: &str = "io.goauthentik.sysd.manage-domains";

/// Elevates the connection `ctrl` runs on; see the module docs. `prompt` is shown in
/// the dialog, so say what the administrator approves; empty keeps the default. Fails
/// when the dialog was cancelled or the account isn't an administrator.
pub async fn elevate(ctrl: &SystemCtrlClient<Channel>, prompt: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    return macos::elevate(ctrl.clone(), prompt.to_owned()).await;
    #[cfg(windows)]
    return win::elevate(ctrl.clone(), prompt.to_owned()).await;
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        #[cfg(target_os = "linux")]
        let _agent = linux::TtyAgent::start();
        let mut exchange = Exchange::start(ctrl.clone(), Vec::new(), prompt.to_owned()).await?;
        exchange.finish().await
    }
}

/// Runs `call`, which needs an administrator, on a new ctrl connection.
///
/// Run as one (e.g. with sudo), it goes through as before; otherwise the connection is
/// elevated with `prompt`, see [`elevate`], and `call` is retried on it.
pub async fn as_admin<T, F, Fut>(prompt: &str, call: F) -> Result<T>
where
    F: Fn(SystemCtrlClient<Channel>) -> Fut,
    Fut: Future<Output = Result<Response<T>, Status>>,
{
    let ctrl = Client::new(SysdSocketID::CTRL).await?.ctrl();
    match call(ctrl.clone()).await {
        Err(s) if s.code() == Code::PermissionDenied => {}
        res => return Ok(res?.into_inner()),
    }
    elevate(&ctrl, prompt).await?;
    Ok(call(ctrl).await?.into_inner())
}

/// One `Elevate` stream.
struct Exchange {
    tx: mpsc::Sender<ElevateRequest>,
    rx: Streaming<ElevateResponse>,
}

impl Exchange {
    async fn start(
        mut ctrl: SystemCtrlClient<Channel>,
        token: Vec<u8>,
        prompt: String,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel(1);
        // Queued before the call, which only returns once sysd answers.
        tx.send(ElevateRequest { token, prompt }).await?;
        let rx = ctrl.elevate(ReceiverStream::new(rx)).await?.into_inner();
        Ok(Self { tx, rx })
    }

    async fn next(&mut self) -> Result<ElevateResponse> {
        match self.rx.message().await? {
            Some(res) => Ok(res),
            None => bail!("sysd ended elevation without an answer"),
        }
    }

    #[cfg_attr(not(windows), expect(dead_code, reason = "only Windows takes turns"))]
    async fn send(&self, token: Vec<u8>) -> Result<()> {
        Ok(self
            .tx
            .send(ElevateRequest {
                token,
                ..Default::default()
            })
            .await?)
    }

    /// Waits for sysd's verdict, for mechanisms that take a single turn.
    #[cfg_attr(windows, expect(dead_code, reason = "Windows takes turns"))]
    async fn finish(&mut self) -> Result<()> {
        if self.next().await?.done {
            Ok(())
        } else {
            bail!("sysd asked for another round")
        }
    }
}
