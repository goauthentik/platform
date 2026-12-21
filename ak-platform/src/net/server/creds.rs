use std::process;

use interprocess::local_socket::tokio::prelude::*;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, Uid, UpdateKind};
use tonic::transport::server::Connected;

use crate::net::server::ConnectedLocalStream;

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "getsockopt FFI")]
fn peer_pid_via_getsockopt(stream: &interprocess::local_socket::tokio::Stream) -> i64 {
    use std::os::fd::{AsFd as _, AsRawFd as _};
    let interprocess::local_socket::tokio::Stream::UdSocket(inner) = stream;
    let fd = inner.as_fd().as_raw_fd();
    let mut pid: libc::pid_t = 0;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "size_of a pid_t always fits socklen_t"
    )]
    let mut len = size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `fd` is a valid socket borrowed from `stream`; `pid`/`len` are live
    // locals and `len` holds the size of the `pid` buffer.
    let ret = unsafe {
        libc::getsockopt(
            fd,
            0, // SOL_LOCAL
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast::<libc::c_void>(),
            &raw mut len,
        )
    };
    if ret == 0 { i64::from(pid) } else { -1 }
}

/// User a process runs as. Works for other users' processes too, whose exe
/// path is not always readable.
pub fn process_user(pid: u32) -> Option<Uid> {
    let pid = Pid::from_u32(pid);
    let mut sys = System::new().ok()?;
    let kind = ProcessRefreshKind::nothing().with_user(UpdateKind::OnlyIfNotSet);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), false, kind);
    sys.process(pid)?.user_id().cloned()
}

/// The peer's audit token, which pins the exact process (pid plus pid
/// version) rather than a pid that may be reused.
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "getsockopt FFI")]
fn peer_audit_token(stream: &interprocess::local_socket::tokio::Stream) -> Option<[u32; 8]> {
    use std::os::fd::{AsFd as _, AsRawFd as _};
    let interprocess::local_socket::tokio::Stream::UdSocket(inner) = stream;
    let fd = inner.as_fd().as_raw_fd();
    let mut token = [0_u32; 8];
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "a 32-byte buffer always fits socklen_t"
    )]
    let mut len = size_of_val(&token) as libc::socklen_t;
    // SAFETY: `fd` is a valid socket borrowed from `stream`; `token` is a live
    // buffer and `len` holds its size in bytes.
    let ret = unsafe {
        libc::getsockopt(
            fd,
            0, // SOL_LOCAL
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast::<libc::c_void>(),
            &raw mut len,
        )
    };
    (ret == 0 && usize::try_from(len).ok() == Some(size_of_val(&token))).then_some(token)
}

/// `SO_PEERPIDFD` (Linux 6.5+); not in libc's glibc API yet. 77 on every
/// architecture we ship (it differs on mips/sparc/parisc).
#[cfg(target_os = "linux")]
const SO_PEERPIDFD: libc::c_int = 77;

/// A pidfd of the peer, which keeps referring to that exact process even if
/// its pid is reused. `None` on kernels before 6.5.
#[cfg(target_os = "linux")]
#[expect(unsafe_code, reason = "getsockopt FFI")]
fn peer_pidfd(
    stream: &interprocess::local_socket::tokio::Stream,
) -> Option<std::sync::Arc<std::os::fd::OwnedFd>> {
    use std::os::fd::{AsFd as _, AsRawFd as _, FromRawFd as _, OwnedFd};
    let interprocess::local_socket::tokio::Stream::UdSocket(inner) = stream;
    let fd = inner.as_fd().as_raw_fd();
    let mut pidfd: libc::c_int = -1;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "size_of a c_int always fits socklen_t"
    )]
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `fd` is a valid socket borrowed from `stream`; `pidfd`/`len` are live
    // locals and `len` holds the size of the `pidfd` buffer.
    let ret = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            SO_PEERPIDFD,
            (&raw mut pidfd).cast::<libc::c_void>(),
            &raw mut len,
        )
    };
    (ret == 0 && pidfd >= 0).then(|| {
        // SAFETY: getsockopt succeeded, so `pidfd` is a fresh descriptor that nothing
        // else owns.
        std::sync::Arc::new(unsafe { OwnedFd::from_raw_fd(pidfd) })
    })
}

impl Connected for ConnectedLocalStream {
    type ConnectInfo = ProcCredentials;

    fn connect_info(&self) -> Self::ConnectInfo {
        let pc = self
            .stream
            .peer_creds()
            .inspect_err(|e| tracing::warn!("Failed to get peer credentials: {e:?}"))
            .ok();
        tracing::trace!("Extracted peer creds: {:?}", pc);
        // LOCAL_PEERCRED carries no pid on macOS, so it's queried separately.
        #[cfg(target_os = "macos")]
        let pid = {
            let pid = peer_pid_via_getsockopt(&self.stream);
            if pid < 0 {
                tracing::warn!("LOCAL_PEERPID getsockopt failed");
            }
            (pid >= 0).then_some(pid)
        };
        #[cfg(not(target_os = "macos"))]
        let pid = pc.as_ref().and_then(|pc| pc.pid()).map(i64::from);
        #[cfg(unix)]
        let uid = pc.and_then(|pc| pc.euid());
        #[cfg(not(unix))]
        let uid = None;
        ProcCredentials {
            pid,
            uid,
            #[cfg(target_os = "macos")]
            audit_token: peer_audit_token(&self.stream),
            #[cfg(target_os = "linux")]
            pidfd: peer_pidfd(&self.stream),
            #[cfg(windows)]
            token: std::sync::Arc::clone(&self.token),
            elevated: std::sync::Arc::clone(&self.elevated),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcCredentials {
    pid: Option<i64>,
    /// Effective uid of the peer, from the kernel. Always `None` on Windows.
    uid: Option<u32>,
    /// Audit token of the peer, from the kernel. Only set for socket peers.
    #[cfg(target_os = "macos")]
    audit_token: Option<[u32; 8]>,
    /// pidfd of the peer, from the kernel. Only set for socket peers.
    #[cfg(target_os = "linux")]
    pidfd: Option<std::sync::Arc<std::os::fd::OwnedFd>>,
    /// Who the peer runs as, from the kernel. Only known once the connection was
    /// read from, see `ConnectedLocalStream`.
    #[cfg(windows)]
    token: std::sync::Arc<std::sync::OnceLock<crate::net::win_pipe::PeerToken>>,
    /// Shared by every request on the connection, see [`Self::mark_elevated`].
    elevated: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl ProcCredentials {
    pub fn new(pid: Option<i64>) -> Self {
        Self {
            pid,
            uid: None,
            #[cfg(target_os = "macos")]
            audit_token: None,
            #[cfg(target_os = "linux")]
            pidfd: None,
            #[cfg(windows)]
            token: std::sync::Arc::default(),
            elevated: std::sync::Arc::default(),
        }
    }

    #[must_use]
    pub fn with_uid(mut self, uid: Option<u32>) -> Self {
        self.uid = uid;
        self
    }

    pub fn current() -> Self {
        Self::new(Some(i64::from(process::id())))
    }

    pub fn uid(&self) -> Option<u32> {
        self.uid
    }

    /// Real uid of the peer: for sudo, the user who ran it, whatever it runs as now.
    #[cfg(target_os = "linux")]
    pub fn real_uid(&self) -> eyre::Result<u32> {
        let pid = self.pid.ok_or_else(|| eyre::eyre!("unknown peer pid"))?;
        let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
        parse_real_uid(&status).ok_or_else(|| eyre::eyre!("no Uid line for pid {pid}"))
    }

    /// Only needed for ak-pam, which is Linux-only.
    #[cfg(not(target_os = "linux"))]
    pub fn real_uid(&self) -> eyre::Result<u32> {
        eyre::bail!("real uid lookup is only supported on Linux")
    }

    /// The peer's pidfd (Linux 6.5+), see [`ProcCredentials::audit_token`].
    #[cfg(target_os = "linux")]
    pub fn pidfd(&self) -> Option<std::sync::Arc<std::os::fd::OwnedFd>> {
        self.pidfd.as_ref().map(std::sync::Arc::clone)
    }

    /// The peer's macOS audit token; `None` elsewhere and for credentials
    /// not taken from a socket (e.g. a pid sysd passed on).
    pub fn audit_token(&self) -> Option<[u32; 8]> {
        #[cfg(target_os = "macos")]
        return self.audit_token;
        #[cfg(not(target_os = "macos"))]
        return None;
    }

    /// Whether the peer runs as root or SYSTEM.
    pub fn is_privileged(&self) -> bool {
        #[cfg(windows)]
        return self.token.get().is_some_and(|t| t.system);
        #[cfg(not(windows))]
        return self.uid == Some(0);
    }

    /// The Windows Terminal Services session the peer runs in, from its token (so the
    /// kernel's word, not the peer's). `None` elsewhere, before the connection was read
    /// from, or if it couldn't be read.
    pub fn wts_session_id(&self) -> Option<u32> {
        #[cfg(windows)]
        return self.token.get()?.session_id;
        #[cfg(not(windows))]
        return None;
    }

    /// The Windows account the peer runs as, as `(domain, name)`, from its token. `None`
    /// elsewhere, before the connection was read from, or if it couldn't be resolved.
    pub fn windows_account(&self) -> Option<(String, String)> {
        #[cfg(windows)]
        return self.token.get()?.account.clone();
        #[cfg(not(windows))]
        return None;
    }

    /// Whether the peer may administer the machine: root, SYSTEM, or an elevated
    /// administrator on Windows.
    pub fn is_admin(&self) -> bool {
        #[cfg(windows)]
        return self.token.get().is_some_and(|t| t.system || t.admin);
        #[cfg(not(windows))]
        return self.is_privileged();
    }

    /// Marks the connection these credentials came from as elevated, for every
    /// request on it from now on. Only for a server that just had an administrator
    /// authenticate for this peer.
    pub fn mark_elevated(&self) {
        self.elevated
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the connection was elevated, see [`Self::mark_elevated`].
    pub fn is_elevated(&self) -> bool {
        self.elevated.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn pid(&self) -> i64 {
        self.pid.unwrap_or(-1)
    }
}

/// `Uid:` in `/proc/<pid>/status` lists the real, effective, saved and filesystem uid.
#[cfg_attr(
    all(not(target_os = "linux"), not(test)),
    expect(dead_code, reason = "only Linux reads /proc")
)]
fn parse_real_uid(status: &str) -> Option<u32> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_uid_is_the_first_uid_field() {
        let status = "Name:\tsudo\nUid:\t1000\t0\t0\t0\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_real_uid(status), Some(1000));
        assert_eq!(parse_real_uid("Name:\tsudo\n"), None);
    }

    #[test]
    fn process_user_current_and_missing() {
        assert!(process_user(std::process::id()).is_some());
        assert!(process_user(u32::MAX).is_none());
    }
}
