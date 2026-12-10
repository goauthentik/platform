use std::process;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, Uid, UpdateKind};
use tonic::transport::server::Connected;

use crate::net::server::ConnectedLocalStream;

use interprocess::local_socket::tokio::prelude::*;

#[cfg(target_os = "macos")]
fn peer_pid_via_getsockopt(stream: &interprocess::local_socket::tokio::Stream) -> i64 {
    use std::os::fd::{AsFd, AsRawFd};
    let interprocess::local_socket::tokio::Stream::UdSocket(inner) = stream;
    let fd = inner.as_fd().as_raw_fd();
    let mut pid: libc::pid_t = 0;
    let mut len: libc::socklen_t = std::mem::size_of::<libc::pid_t>() as _;
    let ret = unsafe {
        libc::getsockopt(
            fd,
            0, // SOL_LOCAL
            libc::LOCAL_PEERPID,
            &mut pid as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };
    if ret == 0 { pid as i64 } else { -1 }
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
fn peer_audit_token(stream: &interprocess::local_socket::tokio::Stream) -> Option<[u32; 8]> {
    use std::os::fd::{AsFd as _, AsRawFd as _};
    let interprocess::local_socket::tokio::Stream::UdSocket(inner) = stream;
    let fd = inner.as_fd().as_raw_fd();
    let mut token = [0u32; 8];
    let mut len: libc::socklen_t = std::mem::size_of_val(&token) as _;
    let ret = unsafe {
        libc::getsockopt(
            fd,
            0, // SOL_LOCAL
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr() as *mut libc::c_void,
            &mut len,
        )
    };
    (ret == 0 && len as usize == std::mem::size_of_val(&token)).then_some(token)
}

/// `SO_PEERPIDFD` (Linux 6.5+); not in libc's glibc API yet. 77 on every
/// architecture we ship (it differs on mips/sparc/parisc).
#[cfg(target_os = "linux")]
const SO_PEERPIDFD: libc::c_int = 77;

/// A pidfd of the peer, which keeps referring to that exact process even if
/// its pid is reused. `None` on kernels before 6.5.
#[cfg(target_os = "linux")]
fn peer_pidfd(
    stream: &interprocess::local_socket::tokio::Stream,
) -> Option<std::sync::Arc<std::os::fd::OwnedFd>> {
    use std::os::fd::{AsFd as _, AsRawFd as _, FromRawFd as _, OwnedFd};
    let interprocess::local_socket::tokio::Stream::UdSocket(inner) = stream;
    let fd = inner.as_fd().as_raw_fd();
    let mut pidfd: libc::c_int = -1;
    let mut len: libc::socklen_t = std::mem::size_of::<libc::c_int>() as _;
    let ret = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            SO_PEERPIDFD,
            &mut pidfd as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };
    (ret == 0 && pidfd >= 0).then(|| std::sync::Arc::new(unsafe { OwnedFd::from_raw_fd(pidfd) }))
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
        let pid = pc.as_ref().and_then(|pc| pc.pid()).map(|p| p as i64);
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
            system: self.system.clone(),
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
    /// Whether the peer runs as SYSTEM, from the kernel. Only known once the
    /// connection was read from, see `ConnectedLocalStream`.
    #[cfg(windows)]
    system: std::sync::Arc<std::sync::OnceLock<bool>>,
}

impl ProcCredentials {
    pub fn new(pid: Option<i64>) -> ProcCredentials {
        ProcCredentials {
            pid,
            uid: None,
            #[cfg(target_os = "macos")]
            audit_token: None,
            #[cfg(target_os = "linux")]
            pidfd: None,
            #[cfg(windows)]
            system: Default::default(),
        }
    }

    pub fn with_uid(mut self, uid: Option<u32>) -> ProcCredentials {
        self.uid = uid;
        self
    }

    pub fn current() -> ProcCredentials {
        Self::new(Some(process::id() as i64))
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
        return self.system.get() == Some(&true);
        #[cfg(not(windows))]
        return self.uid == Some(0);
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
