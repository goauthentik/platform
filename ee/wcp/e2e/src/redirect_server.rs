//! Local stand-in for the authentik sign-in page.
//!
//! One HTML document that navigates to the `goauthentik.io://` redirect `browser-host`'s navigation
//! handler watches for. Records the auth header on every request, so a test can
//! assert `browser-host` injects it rather than only that the flow ended well.

use std::{
    io::{BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn page(token: Option<&str>) -> String {
    // A plain top-level navigation, the shape the real flow ends with.
    let script = token.map_or_default(|token| {
        let target = format!(
            "{}callback?{}={token}",
            ak_ee_wcp_wire::REDIRECT_PREFIX,
            ak_ee_wcp_wire::TOKEN_QUERY_PARAM
        );
        format!("<script>location.href={target:?};</script>")
    });
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>mock \
         sign-in</title></head><body>mock sign-in{script}</body></html>"
    )
}

/// The v1 and v2 auth-header values one request carried.
type ObservedHeaders = (Option<String>, Option<String>);

pub struct RedirectServer {
    /// What the mock `interactive_auth_async` hands back.
    pub url: String,
    auth_headers: Arc<Mutex<Vec<ObservedHeaders>>>,
    shutdown: Arc<AtomicBool>,
    local_port: u16,
}

impl RedirectServer {
    /// Redirects immediately with `token`, completing the sign-in.
    pub fn start(token: &str) -> std::io::Result<Self> {
        Self::serve(Some(token))
    }

    /// Never redirects: the state a user sits in until they authenticate or
    /// back out.
    pub fn start_inert() -> std::io::Result<Self> {
        Self::serve(None)
    }

    fn serve(token: Option<&str>) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let local_port = listener.local_addr()?.port();
        let url = format!("http://127.0.0.1:{local_port}/");

        let auth_headers = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let body = page(token);
        let thread_headers = Arc::clone(&auth_headers);
        let thread_shutdown = Arc::clone(&shutdown);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if thread_shutdown.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(stream) = stream else { continue };
                // Chromium opens speculative sockets that never send a
                // request, so a failed exchange is not an error.
                let _ = serve_one(stream, &body, &thread_headers);
            }
        });

        Ok(Self {
            url,
            auth_headers,
            shutdown,
            local_port,
        })
    }

    /// The auth-header value seen on each request served, in order, with
    /// `None` for a request that carried no such header.
    pub fn observed_auth_headers(&self) -> Vec<Option<String>> {
        self.auth_headers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(v1, _)| v1.clone())
            .collect()
    }

    /// As [`Self::observed_auth_headers`], for the v2 header.
    pub fn observed_auth_v2_headers(&self) -> Vec<Option<String>> {
        self.auth_headers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(_, v2)| v2.clone())
            .collect()
    }
}

impl Drop for RedirectServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Unblock the accept loop so the thread observes the flag and exits.
        let _ = TcpStream::connect(("127.0.0.1", self.local_port));
    }
}

fn serve_one(
    mut stream: TcpStream,
    body: &str,
    auth_headers: &Arc<Mutex<Vec<ObservedHeaders>>>,
) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();

    // Absent on the speculative sockets Chromium opens and never writes to.
    if lines.next().transpose()?.is_none() {
        return Ok(());
    }

    let mut auth_header = None;
    let mut auth_header_v2 = None;
    for line in lines {
        let line = line?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.eq_ignore_ascii_case(ak_ee_wcp_wire::AUTH_HEADER_NAME) {
            auth_header = Some(value.trim().to_owned());
        } else if name.eq_ignore_ascii_case(ak_ee_wcp_wire::AUTH_HEADER_V2_NAME) {
            auth_header_v2 = Some(value.trim().to_owned());
        }
    }
    auth_headers
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((auth_header, auth_header_v2));

    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: \
         {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn serves_a_page_that_navigates_to_the_token_redirect() {
        let server = RedirectServer::start("tok-123").unwrap();

        let mut stream = TcpStream::connect(("127.0.0.1", server.local_port)).unwrap();
        write!(
            stream,
            "GET / HTTP/1.1\r\nHost: localhost\r\n{}: header-abc\r\n\r\n",
            ak_ee_wcp_wire::AUTH_HEADER_NAME
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();

        assert!(response.contains("goauthentik.io://callback?ak-auth-ia-token=tok-123"));
        assert_eq!(
            server.observed_auth_headers(),
            vec![Some("header-abc".to_string())]
        );
    }
}
