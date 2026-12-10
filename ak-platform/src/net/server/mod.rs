use std::{
    fmt, io,
    path::Path,
    pin::Pin,
    task::{Context, Poll},
};

use eyre::Result;
use interprocess::local_socket::{GenericFilePath, ListenerOptions, tokio::prelude::*};
#[cfg(target_os = "linux")]
use interprocess::os::unix::local_socket::ListenerOptionsExt as _;
#[cfg(windows)]
use interprocess::os::windows::{
    local_socket::ListenerOptionsExt as _, security_descriptor::SecurityDescriptor,
};
use ssh_agent_lib::agent::ListeningSocket;
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
};
use tokio_stream::Stream as AsyncStream;
#[cfg(windows)]
use widestring::{U16CStr, u16cstr};

use crate::string::PlatformString;

#[cfg(target_os = "macos")]
mod admin;
pub mod creds;

pub enum SocketPermMode {
    Owner,
    Everyone,
    /// Root/SYSTEM and administrators. On macOS the socket is world-connectable
    /// and each peer is checked on accept instead, see `admin`.
    Admin,
}

impl SocketPermMode {
    /// Named pipes carry no file mode, so the Unix permission bits are expressed
    /// as a DACL instead. `FA` is full access, granted to the pipe's owner (`OW`),
    /// to Everyone (`WD`), or to built-in Administrators (`BA`) plus SYSTEM (`SY`)
    /// — the admin case deliberately omits the owner so an unprivileged creator
    /// cannot reconnect to its own socket. SYSTEM can reach owner pipes, like root
    /// can reach `0600` sockets, which sysd needs to call the user's agent.
    #[cfg(windows)]
    fn security_descriptor(&self) -> Result<SecurityDescriptor> {
        let sddl: &U16CStr = match self {
            Self::Owner => u16cstr!("D:(A;;FA;;;OW)(A;;FA;;;SY)"),
            Self::Everyone => u16cstr!("D:(A;;FA;;;WD)"),
            Self::Admin => u16cstr!("D:(A;;FA;;;BA)(A;;FA;;;SY)"),
        };
        SecurityDescriptor::deserialize(sddl)
            .map_err(|e| eyre::eyre!("failed to build socket security descriptor: {e}"))
    }
}

pub struct ConnectedLocalStream {
    stream: LocalSocketStream,
    /// Whether the peer runs as SYSTEM. Windows only lets a pipe server look at its
    /// client after reading from it, so it's set on the first read.
    #[cfg(windows)]
    system: std::sync::Arc<std::sync::OnceLock<bool>>,
}

impl fmt::Debug for ConnectedLocalStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectedLocalStream").finish()
    }
}

impl AsyncRead for ConnectedLocalStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let res = Pin::new(&mut self.stream).poll_read(cx, buf);
        #[cfg(windows)]
        if matches!(res, Poll::Ready(Ok(()))) && self.system.get().is_none() {
            use std::os::windows::io::AsHandle as _;
            let LocalSocketStream::NamedPipe(pipe) = &self.stream;
            let _ = self
                .system
                .set(crate::net::win_pipe::peer_is_system(pipe.as_handle()));
        }
        res
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl AsyncWrite for ConnectedLocalStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

pub struct ListenerStream {
    rx: mpsc::Receiver<io::Result<ConnectedLocalStream>>,
}

impl fmt::Debug for ListenerStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListenerStream").finish()
    }
}

#[ssh_agent_lib::async_trait]
impl ListeningSocket for ListenerStream {
    type Stream = ConnectedLocalStream;

    async fn accept(&mut self) -> io::Result<Self::Stream> {
        match self.rx.recv().await {
            Some(Ok(stream)) => Ok(stream),
            Some(Err(e)) => Err(e),
            None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "listener closed")),
        }
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl AsyncStream for ListenerStream {
    type Item = io::Result<ConnectedLocalStream>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

#[expect(clippy::unused_async, reason = "public API, callers await it")]
pub async fn listen(path: PlatformString, perm: SocketPermMode) -> Result<ListenerStream> {
    let path_str = path.for_current();

    #[cfg(unix)]
    if let Some(parent) = Path::new(&path_str).parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(not(unix))]
    let _ = Path::new(&path_str);

    let name = path_str.as_str().to_fs_name::<GenericFilePath>()?;

    #[cfg(unix)]
    let mode: libc::mode_t = match perm {
        SocketPermMode::Owner => 0o600,
        SocketPermMode::Everyone => 0o666,
        SocketPermMode::Admin if cfg!(target_os = "macos") => 0o666,
        SocketPermMode::Admin => 0o660,
    };
    #[cfg(target_os = "macos")]
    let admin_only = matches!(perm, SocketPermMode::Admin);
    #[cfg(not(any(unix, windows)))]
    let _ = perm;

    let options = ListenerOptions::new().name(name).try_overwrite(true);
    // Built before the umask swap below so a failure here can't return early
    // with the process umask still restricted.
    #[cfg(windows)]
    let options = options.security_descriptor(perm.security_descriptor()?);

    // Close the TOCTOU window where the socket file briefly exists with
    // permissive default permissions before the final chmod runs. On Linux,
    // fchmod before bind() does this without touching process state; the umask
    // is process-wide and races other threads creating files (e.g. the desktop
    // tray icon ending up in a 0600 directory).
    #[cfg(target_os = "linux")]
    let options = options.mode(mode);
    // fchmod on a socket is EINVAL on macOS, so fall back to the umask there.
    #[cfg(all(unix, not(target_os = "linux")))]
    #[expect(unsafe_code, reason = "umask FFI")]
    // SAFETY: umask only swaps the process file mode mask and cannot fail.
    let old_umask = unsafe { libc::umask(0o777 & !mode) };

    let create_result = options.create_tokio();

    #[cfg(all(unix, not(target_os = "linux")))]
    #[expect(unsafe_code, reason = "umask FFI")]
    // SAFETY: restores the mask saved above; umask cannot fail.
    unsafe {
        libc::umask(old_umask)
    };

    let listener = create_result?;

    // Apply the final file mode to the socket path now that the listener is bound.
    // ListenerOptions::mode() uses fchmod(fd) which returns EINVAL on macOS sockets,
    // so we use path-based chmod here instead.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        #[cfg_attr(
            not(target_os = "macos"),
            expect(clippy::useless_conversion, reason = "mode_t is only u16 on macOS")
        )]
        std::fs::set_permissions(&path_str, std::fs::Permissions::from_mode(u32::from(mode)))?;
    }

    tracing::debug!(path = path_str, "Starting socket server");
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        loop {
            // Stop (and reclaim the socket name) as soon as the ListenerStream is
            // dropped, not only when the next connection fails to be handed over.
            let accepted = tokio::select! {
                () = tx.closed() => break,
                accepted = listener.accept() => accepted,
            };
            match accepted {
                Ok(stream) => {
                    let stream = ConnectedLocalStream {
                        stream,
                        #[cfg(windows)]
                        system: std::sync::Arc::default(),
                    };
                    #[cfg(target_os = "macos")]
                    if admin_only {
                        use tonic::transport::server::Connected as _;
                        let peer = stream.connect_info();
                        let pid = peer.pid();
                        let admitted = tokio::task::spawn_blocking(move || admin::admit(&peer))
                            .await
                            .unwrap_or(false);
                        if !admitted {
                            tracing::warn!(pid, path = path_str, "rejected non-admin peer");
                            continue;
                        }
                    }
                    if tx.send(Ok(stream)).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    break;
                }
            }
        }
    });

    Ok(ListenerStream { rx })
}

#[cfg(test)]
mod tests {
    use super::{SocketPermMode, listen};
    use crate::string::PlatformString;

    fn ps(s: &str) -> PlatformString {
        PlatformString::new_with_default(s)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listen_removes_socket_when_dropped() {
        let path = "/tmp/ak-test-net-drop.sock";
        drop(listen(ps(path), SocketPermMode::Owner).await.unwrap());
        for _ in 0..50 {
            if std::fs::metadata(path).is_err() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("socket still exists after listener was dropped");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listen_creates_socket() {
        let path = "/tmp/ak-test-net-creates.sock";
        let _listener = listen(ps(path), SocketPermMode::Owner).await.unwrap();
        assert!(std::fs::metadata(path).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listen_removes_stale_socket() {
        let path = "/tmp/ak-test-net-stale.sock";
        let _first = listen(ps(path), SocketPermMode::Owner).await.unwrap();
        drop(_first);
        listen(ps(path), SocketPermMode::Owner).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listen_permission_owner() {
        use std::os::unix::fs::MetadataExt;
        let path = "/tmp/ak-test-net-perm-owner.sock";
        let _listener = listen(ps(path), SocketPermMode::Owner).await.unwrap();
        let mode = std::fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn listen_permission_everyone() {
        use std::os::unix::fs::MetadataExt;
        let path = "/tmp/ak-test-net-perm-everyone.sock";
        let _listener = listen(ps(path), SocketPermMode::Everyone).await.unwrap();
        let mode = std::fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o666);
    }

    /// An unsigned non-root peer gets disconnected without being handed out.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn admin_rejects_unsigned_peer() {
        use tokio::io::AsyncReadExt as _;
        use tokio_stream::StreamExt as _;
        if crate::net::server::creds::ProcCredentials::current().is_privileged() {
            return;
        }
        let path = "/tmp/ak-test-net-admin-gate.sock";
        let mut listener = listen(ps(path), SocketPermMode::Admin).await.unwrap();
        let mut client = crate::net::client::connect(ps(path))
            .await
            .unwrap()
            .into_inner();
        let mut buf = [0_u8; 1];
        assert_eq!(client.read(&mut buf).await.unwrap(), 0);
        let accepted =
            tokio::time::timeout(std::time::Duration::from_millis(200), listener.next()).await;
        assert!(accepted.is_err(), "peer was handed out");
    }

    /// The umask is process-wide, so swapping it while binding races any other
    /// thread creating files (this broke the desktop tray icon on Linux).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn listen_leaves_umask_alone() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        // Read via /proc since umask(2) can only be queried by setting it.
        fn umask() -> String {
            std::fs::read_to_string("/proc/self/status")
                .unwrap()
                .lines()
                .find(|l| l.starts_with("Umask:"))
                .unwrap()
                .to_owned()
        }

        let before = umask();
        let done = Arc::new(AtomicBool::new(false));
        let watcher = std::thread::spawn({
            let done = done.clone();
            let before = before.clone();
            move || {
                while !done.load(Ordering::Relaxed) {
                    assert_eq!(umask(), before, "umask changed while listening");
                }
            }
        });

        let path = "/tmp/ak-test-net-umask.sock";
        for _ in 0..200 {
            drop(listen(ps(path), SocketPermMode::Owner).await.unwrap());
        }
        done.store(true, Ordering::Relaxed);
        watcher.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn perm_modes_have_valid_sddl() {
        for perm in [
            SocketPermMode::Owner,
            SocketPermMode::Everyone,
            SocketPermMode::Admin,
        ] {
            perm.security_descriptor().unwrap();
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn listen_creates_pipe() {
        use tokio::net::windows::named_pipe::ClientOptions;
        let path = r"\\.\pipe\ak-test-server-creates";
        let _listener = listen(ps(path), SocketPermMode::Owner).await.unwrap();
        ClientOptions::new().open(path).unwrap();
    }
}
