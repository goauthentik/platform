pub mod client;
pub mod elevate;
pub mod relay;
pub mod server;
#[cfg(target_os = "macos")]
pub mod xpc;
#[cfg(windows)]
mod win_pipe;

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_stream::StreamExt;
    use tonic::transport::server::Connected;

    use crate::{
        net::{client, server, server::SocketPermMode},
        string::PlatformString,
    };

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_roundtrip() {
        let path = PlatformString::new_with_default("/tmp/ak-test-net-roundtrip.sock");

        let mut listener = server::listen(path.clone(), SocketPermMode::Everyone)
            .await
            .unwrap();

        let server_task = tokio::spawn(async move {
            let mut conn = listener.next().await.unwrap().unwrap();
            let mut buf = [0u8; 16];
            let n = conn.read(&mut buf).await.unwrap();
            conn.write_all(&buf[..n]).await.unwrap();
        });

        let mut stream = client::connect(path).await.unwrap().into_inner();
        stream.write_all(b"hello").await.unwrap();
        let mut buf = [0u8; 16];
        let n = stream.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"hello");

        server_task.await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_roundtrip() {
        let path = PlatformString::new_with_default(r"\\.\pipe\ak-test-roundtrip");

        let mut listener = server::listen(path.clone(), SocketPermMode::Everyone)
            .await
            .unwrap();

        let server_task = tokio::spawn(async move {
            let mut conn = listener.next().await.unwrap().unwrap();
            let mut buf = [0u8; 16];
            let n = conn.read(&mut buf).await.unwrap();
            conn.write_all(&buf[..n]).await.unwrap();
        });

        let mut stream = client::connect(path).await.unwrap().into_inner();
        stream.write_all(b"hello").await.unwrap();
        let mut buf = [0u8; 16];
        let n = stream.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"hello");

        server_task.await.unwrap();
    }

    /// Clients connect at identification level; the server must still be able to talk
    /// to them and tell they aren't SYSTEM, once it read from the pipe.
    #[cfg(windows)]
    #[tokio::test]
    async fn windows_grpc_identification() {
        let path = PlatformString::new_with_default(r"\\.\pipe\ak-test-identification");

        let mut listener = server::listen(path.clone(), SocketPermMode::Owner)
            .await
            .unwrap();

        let server_task = tokio::spawn(async move {
            let mut conn = listener.next().await.unwrap().unwrap();
            let ci = conn.connect_info();
            assert!(!ci.is_privileged());
            let mut buf = [0u8; 16];
            let n = conn.read(&mut buf).await.unwrap();
            conn.write_all(&buf[..n]).await.unwrap();
            assert!(!ci.is_privileged());
        });

        let mut stream = client::connect(path).await.unwrap().into_inner();
        stream.write_all(b"hello").await.unwrap();
        let mut buf = [0u8; 16];
        let n = stream.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"hello");

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn listen_connect_peer_creds() {
        let path = PlatformString::new()
            .with_linux("/tmp/ak-proc-info.sock")
            .with_windows(r"\\.\pipe\ak-ak-proc-info");
        let mut _listener = server::listen(path.clone(), SocketPermMode::Owner)
            .await
            .unwrap();
        #[cfg(unix)]
        assert!(std::fs::metadata(path.clone().for_current()).is_ok());
        let _c = client::connect(path).await.unwrap();
        let conn = _listener.next().await.unwrap().unwrap();
        let ci = conn.connect_info();
        assert_eq!(ci.pid(), std::process::id() as i64);
        #[cfg(unix)]
        assert_eq!(ci.uid(), Some(unsafe { libc::geteuid() }));
        #[cfg(windows)]
        assert_eq!(ci.uid(), None);
        #[cfg(target_os = "linux")]
        assert!(ci.pidfd().is_some(), "SO_PEERPIDFD needs Linux 6.5+");
        #[cfg(target_os = "macos")]
        assert_eq!(
            ci.audit_token().map(|t| t[5]),
            Some(std::process::id()),
            "audit token names the peer"
        );
    }
}
