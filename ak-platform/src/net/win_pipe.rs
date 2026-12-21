//! Named pipe helpers for telling who is on the other end of a pipe, without letting
//! the other end act as us.
#![expect(unsafe_code, reason = "Win32 named pipe and token FFI")]

use std::{
    io,
    os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle},
    time::Duration,
};

use interprocess::{
    local_socket::tokio::Stream, os::windows::named_pipe::local_socket::tokio::Stream as PipeStream,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE, HANDLE},
        Security::{
            CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, IsWellKnownSid,
            LookupAccountSidW, PSID, RevertToSelf, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
            TokenSessionId, TokenUser, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
        },
        System::{
            Pipes::ImpersonateNamedPipeClient,
            Threading::{GetCurrentThread, OpenThreadToken},
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

/// Connects at identification level, so the server can tell who we are but can't act
/// as us. `interprocess` leaves the default impersonation level.
pub(super) async fn connect(path: &str) -> io::Result<Stream> {
    let path = HSTRING::from(path);
    loop {
        if let Some(h) = open(&path)? {
            return PipeStream::try_from(h)
                .map(Stream::from)
                .map_err(|e| io::Error::other(e.to_string()));
        }
        // All server instances are taken; one frees up once a connection is accepted.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// `None` while the pipe is busy. Kept out of [`connect`] so the raw, non-`Send`
/// `HANDLE` never lives across an await.
fn open(path: &HSTRING) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: `path` is a live, NUL-terminated HSTRING; no security attributes or
    // template handle are passed.
    let handle = unsafe {
        CreateFileW(
            path,
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    };
    match handle {
        // SAFETY: we just opened this handle and nothing else owns it.
        Ok(h) => Ok(Some(unsafe { OwnedHandle::from_raw_handle(h.0) })),
        Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => Ok(None),
        // CreateFileW fails with Win32 errors, which live in the HRESULT's low bits.
        Err(e) => Err(io::Error::from_raw_os_error(e.code().0 & 0xffff)),
    }
}

/// Who the client of a server pipe is, from its token.
#[derive(Clone, Debug, Default)]
pub(crate) struct PeerToken {
    /// Runs as SYSTEM.
    pub(crate) system: bool,
    /// Has Administrators enabled, i.e. is elevated.
    pub(crate) admin: bool,
    /// The Terminal Services session the client runs in, from its token. `None` if it
    /// couldn't be read.
    pub(crate) session_id: Option<u32>,
    /// The account the client runs as, as `(domain, name)`. `None` if it couldn't be
    /// resolved.
    pub(crate) account: Option<(String, String)>,
}

/// Who the client of a server pipe is. Windows only lets a server look at its client
/// once it has read from the pipe, so this comes back empty before the first read.
pub(super) fn peer_token(pipe: BorrowedHandle<'_>) -> PeerToken {
    // SAFETY: `pipe` is a valid borrowed server pipe handle; `token`, `buf`, `sid` and
    // the lengths are live locals sized as passed; the thread reverts to self (or
    // aborts) before anything else runs; `buf` is only read as TOKEN_USER after
    // GetTokenInformation succeeded and is u64-aligned for it.
    unsafe {
        if ImpersonateNamedPipeClient(HANDLE(pipe.as_raw_handle())).is_err() {
            return PeerToken::default();
        }
        let mut token = HANDLE::default();
        // As self: an identification-level token can't be used to open anything.
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &raw mut token);
        // Carrying on with the client's identity on this thread is never acceptable.
        if RevertToSelf().is_err() {
            std::process::abort();
        }
        if opened.is_err() {
            return PeerToken::default();
        }
        // u64s to satisfy TOKEN_USER's alignment.
        let mut buf = [0_u64; 64];
        let mut len = 0_u32;
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "512-byte buffer always fits u32"
        )]
        let info = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &raw mut len,
        );
        let system = info.is_ok()
            && IsWellKnownSid(
                (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                WinLocalSystemSid,
            )
            .as_bool();
        let admin = token_is_admin(token);
        let session_id = token_session_id(token);
        let account = if info.is_ok() {
            sid_account((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid)
        } else {
            None
        };
        let _ = CloseHandle(token);
        PeerToken {
            system,
            admin,
            session_id,
            account,
        }
    }
}

/// The `(domain, name)` of the account `sid` names, resolved on this machine.
///
/// # Safety
/// `sid` must point to a valid SID that outlives the call.
unsafe fn sid_account(sid: PSID) -> Option<(String, String)> {
    let mut name = [0_u16; 256];
    let mut domain = [0_u16; 256];
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "256-element buffers always fit u32"
    )]
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: both buffers are live and sized as passed, the lengths and `kind` are live
    // out-params, and `sid` is valid per the function's contract.
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &raw mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut domain_len,
            &raw mut kind,
        )
    }
    .ok()?;
    let read = |buf: &[u16], len: u32| {
        usize::try_from(len)
            .ok()
            .and_then(|l| buf.get(..l))
            .map(String::from_utf16_lossy)
    };
    Some((read(&domain, domain_len)?, read(&name, name_len)?))
}

/// The Terminal Services session `token` belongs to.
///
/// # Safety
/// `token` must be an open token with `TOKEN_QUERY` access.
unsafe fn token_session_id(token: HANDLE) -> Option<u32> {
    let mut session_id = 0_u32;
    let mut len = 0_u32;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "size of a u32 always fits u32"
    )]
    let size = size_of::<u32>() as u32;
    // SAFETY: `session_id` is a live u32 of `size` bytes and `len` a live out-param;
    // `token` is valid per the function's contract.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenSessionId,
            Some((&raw mut session_id).cast()),
            size,
            &raw mut len,
        )
    }
    .is_ok();
    ok.then_some(session_id)
}

/// Whether `token` has the Administrators group enabled. A UAC-filtered token only
/// has it for deny, so this is only true when elevated, which is what the Admin DACL
/// in `net::server` draws the line at too.
///
/// # Safety
/// `token` must be an open impersonation (or identification) token with
/// `TOKEN_QUERY` access.
unsafe fn token_is_admin(token: HANDLE) -> bool {
    // SECURITY_MAX_SID_SIZE (68) bytes, in u64s for alignment.
    let mut sid = [0_u64; 9];
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "72-byte buffer always fits u32"
    )]
    let mut sid_len = size_of_val(&sid) as u32;
    let sid = PSID(sid.as_mut_ptr().cast());
    let mut member = windows::core::BOOL::default();
    // SAFETY: `sid` points at a buffer of `sid_len` bytes; `token` is valid per the
    // function's contract and `member` a live out-parameter.
    unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            None,
            Some(sid),
            &raw mut sid_len,
        )
        .is_ok()
            && CheckTokenMembership(Some(token), sid, &raw mut member).is_ok()
            && member.as_bool()
    }
}
