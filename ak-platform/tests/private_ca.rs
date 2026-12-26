//! Regression test for goauthentik/platform#1533: HTTP clients must trust private CAs from the
//! OS trust store, not only a bundled root list (`webpki-roots`).
//!
//! On Linux the platform verifier reads the trust store via `SSL_CERT_FILE`, so pointing it at a
//! private CA stands in for installing that CA system-wide. Its own test binary, since it changes
//! the process environment.
//!
//! The CA and `localhost` certificate come from `crtls` in `AK_TEST_PRIVATE_CA_DIR` (see
//! `.github/workflows/test.yml`); without it the test is skipped. Locally:
//! `docker run --rm -v "$PWD/cache/private-ca:/out" ghcr.io/beryju/crtls ca generate -o /out`, then
//! the same with `cert generate localhost -o /out`.
#![cfg(target_os = "linux")]

use std::sync::Arc;

use eyre::{Result, ensure};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};
use tokio_rustls::{TlsAcceptor, rustls::ServerConfig};

#[tokio::test]
async fn client_trusts_private_ca_from_os_store() -> Result<()> {
    let Ok(dir) = std::env::var("AK_TEST_PRIVATE_CA_DIR") else {
        eprintln!("AK_TEST_PRIVATE_CA_DIR not set, skipping");
        return Ok(());
    };
    #[expect(
        unsafe_code,
        reason = "only test in this binary; runs before any client reads the env"
    )]
    // SAFETY: no other thread reads or writes the environment yet.
    unsafe {
        std::env::set_var("SSL_CERT_FILE", format!("{dir}/ca.pem"));
        std::env::remove_var("SSL_CERT_DIR");
    }

    let certs = CertificateDer::pem_file_iter(format!("{dir}/cert_localhost.pem"))?
        .collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(format!("{dir}/cert_localhost.key"))?;
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    let acceptor = TlsAcceptor::from(Arc::new(config));

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await?;
        let mut tls = acceptor.accept(tcp).await?;
        let mut buf = [0; 1024];
        let _ = tls.read(&mut buf).await?;
        tls.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await?;
        tls.shutdown().await
    });

    let res = ak_platform::http::client_builder()
        .build()?
        .get(format!("https://localhost:{port}/"))
        .send()
        .await?;
    ensure!(res.status() == 204, "unexpected status {}", res.status());
    server.await??;
    Ok(())
}
