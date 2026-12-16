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

/// Elevates the connection `ctrl` runs on; see the module docs.
///
/// `prompt` is shown in the dialog, so say what the administrator approves; empty
/// keeps the default. Fails when the dialog was cancelled or the account isn't an
/// administrator.
pub async fn elevate(ctrl: &SystemCtrlClient<Channel>, prompt: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    return elevate_with(ctrl, prompt.to_owned(), linux::Client::start).await;
    #[cfg(target_os = "macos")]
    return elevate_with(ctrl, prompt.to_owned(), macos::Client::new).await;
    #[cfg(windows)]
    {
        // We show the dialog, so sysd gets no prompt.
        let prompt = prompt.to_owned();
        return elevate_with(ctrl, String::new(), move || win::Client::prompt(&prompt)).await;
    }
}

/// The client's half of the handshake on one platform.
pub trait Mechanism {
    /// Our next token for sysd, given its last one (`None` to begin), and whether sysd
    /// still has to answer it.
    fn step(&mut self, input: Option<&[u8]>) -> Result<(Vec<u8>, bool)>;
}

/// Elevates the connection `ctrl` runs on with the [`Mechanism`] `start` returns,
/// sending sysd `prompt`.
///
/// The dialogs block, and the macOS and Windows handles stay on one thread, so it all
/// runs on a blocking thread.
pub async fn elevate_with<M, F>(
    ctrl: &SystemCtrlClient<Channel>,
    prompt: String,
    start: F,
) -> Result<()>
where
    M: Mechanism,
    F: FnOnce() -> Result<M> + Send + 'static,
{
    let ctrl = ctrl.clone();
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut mechanism = start()?;
        let (token, mut more) = mechanism.step(None)?;
        rt.block_on(async {
            let mut exchange = Exchange::start(ctrl, token, prompt).await?;
            loop {
                let res = exchange.next().await?;
                if res.done {
                    return Ok(());
                }
                if !more {
                    bail!("sysd asked for another round after authentication finished");
                }
                let (token, next) = mechanism.step(Some(&res.token))?;
                more = next;
                exchange.send(token).await?;
            }
        })
    })
    .await?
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

    async fn send(&self, token: Vec<u8>) -> Result<()> {
        Ok(self
            .tx
            .send(ElevateRequest {
                token,
                ..Default::default()
            })
            .await?)
    }
}
