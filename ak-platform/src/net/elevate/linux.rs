//! `pkexec` execs the relay in place with the caller's stdio, so an anonymous
//! pipe pair from `Stdio::piped()` crosses the privilege boundary intact and
//! nothing else can reach it.

use eyre::{Result, WrapErr as _};
use std::process::Stdio;
use tokio::{io::join, process::Command};
use tonic::transport::Channel;

use super::{channel_from_connector, relay_ready};
use crate::paths::sysd_ctrl_relay_path;

pub(super) async fn connect() -> Result<Channel> {
    channel_from_connector(async move || {
        // pkexec wants an absolute path to a root-owned, not group/other-writable
        // program, matching `exec.path` in the polkit action.
        let mut child = Command::new("pkexec")
            .arg(sysd_ctrl_relay_path().for_current())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let (Some(stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::Error::other("relay child has no stdio pipes"));
        };

        if let Err(e) = relay_ready(&mut stdout).await {
            // pkexec's documented exit codes for a dismissed or failed prompt.
            return Err(match child.wait().await.ok().and_then(|s| s.code()) {
                Some(126) => std::io::Error::other("authorization was cancelled"),
                Some(127) => std::io::Error::other("authorization failed"),
                _ => e,
            });
        }

        // Dropping the un-awaited child is fine: tokio reaps it in the
        // background once the relay exits.
        drop(child);
        Ok(join(stdout, stdin))
    })
    .await
    .wrap_err("failed to elevate for sysd CTRL access")
}
