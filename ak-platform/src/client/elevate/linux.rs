//! A text polkit agent, so polkit can ask for the password in a terminal.

use std::{
    io::{IsTerminal as _, Read as _},
    os::fd::AsRawFd as _,
    process::{Child, Command},
};

use eyre::Result;

use super::Mechanism;

/// sysd asks polkit, so there's nothing to hand it. A text agent, if one started, lives
/// until sysd answered.
pub(super) struct Client {
    _agent: Option<TtyAgent>,
}

impl Client {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "shaped like the other platforms' clients"
    )]
    pub(super) fn start() -> Result<Self> {
        Ok(Self {
            _agent: TtyAgent::start(),
        })
    }
}

impl Mechanism for Client {
    fn step(&mut self, _input: Option<&[u8]>) -> Result<(Vec<u8>, bool)> {
        Ok((Vec::new(), false))
    }
}

/// A text polkit agent for this process, started like `systemctl` does, so polkit
/// can ask for the password in the terminal over SSH or on a console. With
/// `--fallback` it stays out of the way of a graphical agent serving the session.
struct TtyAgent(Child);

impl TtyAgent {
    /// `None` without a terminal or without `pkttyagent`; polkit then uses
    /// whatever agent the session has, if any.
    fn start() -> Option<Self> {
        if !std::io::stdin().is_terminal() {
            return None;
        }
        let (mut ready, notify) = std::io::pipe().ok()?;
        let fd = notify.as_raw_fd();
        // pkttyagent closes it once registered, so it must survive the exec.
        #[expect(unsafe_code, reason = "fcntl FFI")]
        // SAFETY: `fd` is an open descriptor we own; this only clears FD_CLOEXEC.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, 0_i32) }.is_negative() {
            return None;
        }
        let child = Command::new("pkttyagent")
            .arg("--process")
            .arg(std::process::id().to_string())
            .arg("--fallback")
            .arg("--notify-fd")
            .arg(fd.to_string())
            .spawn()
            .ok()?;
        drop(notify);
        // EOF once it registered, or exited without.
        let _ = ready.read_to_end(&mut Vec::new());
        Some(Self(child))
    }
}

impl Drop for TtyAgent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
