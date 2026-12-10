//! Access to sysd's admin-only CTRL socket (`SysdSocketID::CTRL`,
//! `SocketPermMode::Admin`) from an unprivileged process such as the desktop
//! app, without running the whole caller elevated.
//!
//! - **Linux**: `pkexec` runs the `ak-sysd-ctrl-relay` helper, which pumps
//!   bytes between its stdin/stdout (pipes only this process holds) and the
//!   CTRL socket.
//! - **Windows**: the caller listens on a randomly-named, single-instance pipe
//!   only its owner and Administrators can open, then launches the same relay
//!   via `ShellExecuteExW("runas", ...)` with the pipe name as its argument;
//!   handle inheritance doesn't survive the UAC broker.
//! - **macOS**: no relay; sysd admits the signed desktop app directly when it
//!   runs as an admin user, see `net::server::admin`.
//!
//! The relay exits after [`RELAY_IDLE_TIMEOUT`] without traffic. The channel
//! here is shared, so callers elevate once per session; after the relay exits,
//! the channel's next reconnect elevates again.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

use std::time::Duration;

use eyre::Result;
use hyper_util::rt::TokioIo;
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite},
    sync::OnceCell,
};
use tonic::transport::{Channel, Uri};
use tower::service_fn;

use crate::grpc::dummy_endpoint;

/// How long the relay keeps an idle session; matches polkit's
/// `auth_admin_keep`.
pub const RELAY_IDLE_TIMEOUT: Duration = Duration::from_mins(5);

/// The relay writes this once it reached the CTRL socket, before any gRPC
/// traffic, so a failed elevation shows up as a clear error at connect time.
pub const RELAY_READY: u8 = 1;

static CHANNEL: OnceCell<Channel> = OnceCell::const_new();

/// Builds a `Channel` from a per-connection-attempt async factory; the
/// connector ignores the URI tonic hands it and dials its own transport.
#[cfg_attr(
    target_os = "macos",
    expect(dead_code, reason = "macOS dials CTRL directly")
)]
async fn channel_from_connector<F, Fut, T>(mut connect: F) -> Result<Channel>
where
    F: FnMut() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = std::io::Result<T>> + Send + 'static,
    T: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let channel = dummy_endpoint()?
        .connect_with_connector(service_fn(move |_: Uri| {
            let fut = connect();
            async move { fut.await.map(TokioIo::new) }
        }))
        .await?;
    Ok(channel)
}

/// Waits for the relay's [`RELAY_READY`] byte.
#[cfg_attr(
    target_os = "macos",
    expect(dead_code, reason = "macOS dials CTRL directly")
)]
async fn relay_ready<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<()> {
    match stream.read_u8().await? {
        RELAY_READY => Ok(()),
        b => Err(std::io::Error::other(format!(
            "unexpected relay handshake byte {b}"
        ))),
    }
}

/// A `Channel` to sysd's CTRL socket, elevating if needed. Shared across
/// callers; see the module docs for when it prompts.
pub async fn elevated_sysd_ctrl_channel() -> Result<Channel> {
    CHANNEL.get_or_try_init(connect).await.cloned()
}

async fn connect() -> Result<Channel> {
    #[cfg(target_os = "linux")]
    return linux::connect().await;
    #[cfg(windows)]
    return windows::connect().await;
    #[cfg(target_os = "macos")]
    {
        use crate::paths::{SysdSocketID, sysd_socket_path};
        Ok(crate::grpc::grpc_endpoint(sysd_socket_path(SysdSocketID::CTRL).for_current()).await?)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    eyre::bail!("elevated CTRL access is not implemented on this platform")
}
