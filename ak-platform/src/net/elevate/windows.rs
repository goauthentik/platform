//! `ShellExecuteExW("runas", ...)` is brokered by `appinfo.exe`, so inherited
//! handles never reach the elevated child the way pipes pass through `pkexec`.
//! Instead this (unprivileged) process creates a randomly-named pipe that only
//! its owner and Administrators can open, limited to one instance so nobody
//! can create a second instance of the name for the relay to land on, then
//! launches the relay elevated and lets it connect in as the client. A
//! same-user process that connects first can only make this attempt fail.
//!
//! Not built or run on Windows locally; CI compiles it.

use std::{ffi::c_void, time::Duration};

use eyre::{Result, WrapErr as _, bail};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tonic::transport::Channel;
use windows::{
    Win32::{
        Foundation::HWND,
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        UI::{
            Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

use super::{channel_from_connector, relay_ready};
use crate::paths::sysd_ctrl_relay_path;

/// Owner (`OW`) and built-in Administrators (`BA`) get full access.
const PIPE_SDDL: PCWSTR = w!("D:(A;;GA;;;OW)(A;;GA;;;BA)");

/// How long the launched relay gets to connect and reach sysd. The UAC prompt
/// itself is not counted: `ShellExecuteExW` returns once it's answered.
const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) async fn connect() -> Result<Channel> {
    // Each (re)connect elevates again; the relay exits when idle.
    channel_from_connector(async move || {
        elevate()
            .await
            .map_err(|e| std::io::Error::other(format!("{e:?}")))
    })
    .await
    .wrap_err("failed to elevate for sysd CTRL access")
}

async fn elevate() -> Result<NamedPipeServer> {
    let pipe_name = format!(r"\\.\pipe\ak-sysd-ctrl-relay-{}", uuid::Uuid::new_v4());
    let mut server = create_pipe(&pipe_name)?;

    // `SEE_MASK_NOASYNC` blocks until the consent dialog is answered.
    let launch_name = pipe_name.clone();
    tokio::task::spawn_blocking(move || launch_relay_elevated(&launch_name))
        .await
        .wrap_err("elevated relay launch task panicked")??;

    tokio::time::timeout(RELAY_CONNECT_TIMEOUT, async {
        server.connect().await?;
        relay_ready(&mut server).await
    })
    .await
    .wrap_err("relay helper did not connect in time")?
    .wrap_err("relay helper failed to connect")?;
    Ok(server)
}

#[expect(unsafe_code, reason = "security descriptor FFI")]
fn create_pipe(pipe_name: &str) -> Result<NamedPipeServer> {
    let mut psd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `PIPE_SDDL` is a valid NUL-terminated string and `psd` a live
    // out-pointer. The descriptor is never freed: a few hundred bytes per
    // elevation.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PIPE_SDDL,
            windows::Win32::Security::SDDL_REVISION_1,
            &raw mut psd,
            None,
        )
    }
    .wrap_err("ConvertStringSecurityDescriptorToSecurityDescriptorW failed")?;

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "size_of SECURITY_ATTRIBUTES always fits u32"
    )]
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: psd.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: `attributes` points at the valid descriptor built above and
    // outlives the call, which copies it into the pipe.
    let server = unsafe {
        ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .create_with_security_attributes_raw(
                pipe_name,
                (&raw const attributes).cast_mut().cast::<c_void>(),
            )
    }
    .wrap_err("failed to create rendezvous pipe")?;
    Ok(server)
}

#[expect(unsafe_code, reason = "ShellExecuteExW FFI")]
fn launch_relay_elevated(pipe_name: &str) -> Result<()> {
    let file = HSTRING::from(sysd_ctrl_relay_path().for_current());
    let params = HSTRING::from(pipe_name);

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "size_of SHELLEXECUTEINFOW always fits u32"
    )]
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        hwnd: HWND::default(),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    // SAFETY: `info` and the strings it points at live for the whole call.
    if let Err(e) = unsafe { ShellExecuteExW(&raw mut info) } {
        // ERROR_CANCELLED (1223) when the consent dialog is dismissed.
        if e.code() == windows::core::HRESULT::from_win32(1223) {
            bail!("authorization was cancelled");
        }
        bail!("ShellExecuteExW(runas) failed: {e}");
    }
    Ok(())
}
