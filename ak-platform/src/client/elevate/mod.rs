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
use tonic::{Streaming, transport::Channel};

use crate::generated::sys_ctrl::{
    ElevateRequest, ElevateResponse, system_ctrl_client::SystemCtrlClient,
};

#[cfg(target_os = "macos")]
mod macos;
/// Shared with sysd's side of the handshake.
#[cfg(windows)]
pub mod win;

/// The macOS authorization right, and polkit action, that elevation requires.
pub const RIGHT: &str = "io.goauthentik.sysd.manage-domains";

/// Elevates the connection `ctrl` runs on; see the module docs. Fails when the dialog
/// was cancelled or the account isn't an administrator.
pub async fn elevate(ctrl: &SystemCtrlClient<Channel>) -> Result<()> {
    #[cfg(target_os = "macos")]
    return macos::elevate(ctrl.clone()).await;
    #[cfg(windows)]
    return win::elevate(ctrl.clone()).await;
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let mut exchange = Exchange::start(ctrl.clone(), Vec::new()).await?;
        exchange.finish().await
    }
}

/// One `Elevate` stream.
struct Exchange {
    tx: mpsc::Sender<ElevateRequest>,
    rx: Streaming<ElevateResponse>,
}

impl Exchange {
    async fn start(mut ctrl: SystemCtrlClient<Channel>, token: Vec<u8>) -> Result<Self> {
        let (tx, rx) = mpsc::channel(1);
        // Queued before the call, which only returns once sysd answers.
        tx.send(ElevateRequest { token }).await?;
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
        Ok(self.tx.send(ElevateRequest { token }).await?)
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
