//! Elevated relay that lets an unprivileged caller (the desktop app) reach
//! sysd's admin-only CTRL socket on Linux and Windows. See
//! `ak_platform::net::elevate` for how each platform launches it; this crate
//! only pumps bytes between the rendezvous and the CTRL socket. macOS doesn't
//! use it: sysd checks the caller's code signature there instead.
//!
//! No window or console ever appears: `windows_subsystem = "windows"` avoids
//! the console flash, and `pkexec` doesn't allocate a terminal.

#![cfg_attr(windows, windows_subsystem = "windows")]

use ak_platform::{
    net::{
        client,
        elevate::{RELAY_IDLE_TIMEOUT, RELAY_READY},
    },
    paths::{SysdSocketID, sysd_socket_path},
    string::PlatformString,
};
use eyre::WrapErr as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

/// Dials sysd's CTRL socket, signals [`RELAY_READY`], then pumps bytes until
/// either side closes or nothing moves for [`RELAY_IDLE_TIMEOUT`].
pub async fn relay_to_ctrl<S>(rendezvous: S) -> eyre::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // `client::connect()` wraps the stream in `TokioIo` for tonic; unwrap it
    // back to the tokio-native stream.
    let ctrl = client::connect(sysd_socket_path(SysdSocketID::CTRL))
        .await
        .wrap_err("failed to connect to sysd CTRL socket")?
        .into_inner();
    let (mut caller_rx, mut caller_tx) = tokio::io::split(rendezvous);
    let (mut ctrl_rx, mut ctrl_tx) = tokio::io::split(ctrl);
    caller_tx.write_u8(RELAY_READY).await?;
    caller_tx.flush().await?;

    let mut up = vec![0_u8; 16 * 1024];
    let mut down = vec![0_u8; 16 * 1024];
    loop {
        // Both reads are cancel-safe, so losing the select drops no data.
        let read = tokio::time::timeout(RELAY_IDLE_TIMEOUT, async {
            tokio::select! {
                n = caller_rx.read(&mut up) => (n, true),
                n = ctrl_rx.read(&mut down) => (n, false),
            }
        })
        .await;
        let Ok((n, from_caller)) = read else {
            tracing::info!("idle, exiting");
            return Ok(());
        };
        let n = n.wrap_err("relay read failed")?;
        if n == 0 {
            return Ok(());
        }
        if from_caller {
            ctrl_tx.write_all(&up[..n]).await?;
        } else {
            caller_tx.write_all(&down[..n]).await?;
            caller_tx.flush().await?;
        }
    }
}

#[ak_meta::main("ak-sysd-ctrl-relay")]
async fn main() -> eyre::Result<()> {
    // Never log to stdout: on Linux, stdout is the rendezvous.
    ak_platform::log::LogBuilder::new(
        PlatformString::new()
            .with_windows("authentik sysd CTRL relay")
            .with_linux("ak-sysd-ctrl-relay"),
    )
    .allow_stdout(false)
    .default_level(ak_platform::log::LevelFilter::Info)
    .with_default_filters()
    .enable();

    #[cfg(target_os = "linux")]
    return linux::run().await;
    #[cfg(windows)]
    return windows::run().await;
    #[cfg(not(any(target_os = "linux", windows)))]
    eyre::bail!("ak-sysd-ctrl-relay is only used on Linux and Windows");
}
