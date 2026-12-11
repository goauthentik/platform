//! Win32 GUI-session helpers, ported from Fleet's `execuser_windows.go`.
#![expect(unsafe_code, reason = "Win32 session and process creation FFI")]

use std::{ffi::c_void, ptr::null_mut};

use eyre::{Result, bail};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{DuplicateTokenEx, SecurityImpersonation, TOKEN_ALL_ACCESS, TokenPrimary},
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            RemoteDesktop::{
                WTS_SESSION_INFOW, WTSActive, WTSEnumerateSessionsW, WTSFreeMemory,
                WTSGetActiveConsoleSessionId, WTSQueryUserToken,
            },
            Threading::{
                CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
                PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTUPINFOW,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

const DESKTOP: &str = "winsta0\\default";
const SW_SHOW: u16 = 5;

/// The launcher always targets the active session's token, so no username
/// is needed.
#[expect(
    clippy::unnecessary_wraps,
    reason = "signature shared with the other platforms"
)]
pub(super) fn logged_in_via_gui() -> Result<Option<String>> {
    Ok(Some(String::new()))
}

pub(super) fn run(path: &str, _user: &str, env: &[(&str, &str)]) -> Result<()> {
    spawn_as_session(path, active_session_id()?, env)
}

/// Active GUI session, falling back to the physical console.
fn active_session_id() -> Result<u32> {
    let mut info: *mut WTS_SESSION_INFOW = null_mut();
    let mut count: u32 = 0;
    // SAFETY: `info` and `count` are valid out-params; on success `info` points to `count`
    // initialized entries, which are only read before being freed once by `WTSFreeMemory`.
    unsafe {
        WTSEnumerateSessionsW(None, 0, 1, &raw mut info, &raw mut count)
            .map_err(|e| eyre::eyre!("WTSEnumerateSessions failed: {e}"))?;
        let sessions = std::slice::from_raw_parts(info, usize::try_from(count)?);
        let found = sessions
            .iter()
            .find(|s| s.State == WTSActive)
            .map(|s| s.SessionId);
        WTSFreeMemory(info.cast::<c_void>());
        match found.unwrap_or_else(|| WTSGetActiveConsoleSessionId()) {
            u32::MAX => bail!("no active console session"),
            id => Ok(id),
        }
    }
}

/// Spawns `path` as the user of `session_id`, in their environment and desktop.
fn spawn_as_session(path: &str, session_id: u32, env: &[(&str, &str)]) -> Result<()> {
    // WTSQueryUserToken -> DuplicateTokenEx -> CreateProcessAsUserW.
    // SAFETY: the token handles are valid out-params, only used after the call that filled
    // them succeeded, and each is closed exactly once after its last use.
    unsafe {
        let mut user_token = HANDLE::default();
        WTSQueryUserToken(session_id, &raw mut user_token)
            .map_err(|e| eyre::eyre!("WTSQueryUserToken failed: {e}"))?;

        let mut token = HANDLE::default();
        let dup = DuplicateTokenEx(
            user_token,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &raw mut token,
        );
        let _ = CloseHandle(user_token);
        dup.map_err(|e| eyre::eyre!("DuplicateTokenEx failed: {e}"))?;

        let result = spawn_with_token(token, path, env);
        let _ = CloseHandle(token);
        result
    }
}

unsafe fn spawn_with_token(token: HANDLE, path: &str, env: &[(&str, &str)]) -> Result<()> {
    let mut env_ptr: *mut c_void = null_mut();
    // Inherit sysd's own environment too, like Go's execuser did.
    // SAFETY: `env_ptr` is a valid out-param and `token` is a live primary token.
    unsafe { CreateEnvironmentBlock(&raw mut env_ptr, Some(token), true) }
        .map_err(|e| eyre::eyre!("CreateEnvironmentBlock failed: {e}"))?;
    // SAFETY: on success `CreateEnvironmentBlock` returns a double-null-terminated UTF-16
    // block that stays valid until `DestroyEnvironmentBlock` below.
    let env = unsafe { build_environment(env_ptr.cast_const().cast::<u16>(), env) };
    // SAFETY: `env_ptr` came from `CreateEnvironmentBlock` and was copied above; it is not
    // used after this call.
    let _ = unsafe { DestroyEnvironmentBlock(env_ptr) };

    let app: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut desktop: Vec<u16> = DESKTOP.encode_utf16().chain(std::iter::once(0)).collect();

    let si = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>())?,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        dwFlags: STARTF_USESHOWWINDOW,
        wShowWindow: SW_SHOW,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    // SAFETY: `app`, `desktop` and `env` are NUL-terminated buffers that outlive the call,
    // `token` is a live primary token, and `si`/`pi` are valid for reads/writes.
    unsafe {
        CreateProcessAsUserW(
            Some(token),
            PCWSTR(app.as_ptr()),
            None,
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(CREATE_UNICODE_ENVIRONMENT.0 | CREATE_NEW_CONSOLE.0),
            Some(env.as_ptr().cast::<c_void>()),
            PCWSTR::null(),
            &raw const si,
            &raw mut pi,
        )
    }
    .map_err(|e| eyre::eyre!("CreateProcessAsUser failed: {e}"))?;

    // SAFETY: both handles were returned by the successful `CreateProcessAsUserW` and are
    // not used afterwards.
    unsafe {
        let _ = CloseHandle(pi.hProcess);
        let _ = CloseHandle(pi.hThread);
    }
    Ok(())
}

/// Copies the user's env block (`KEY=VALUE\0`-joined, double-null terminated)
/// and appends the agent's own variables.
unsafe fn build_environment(ptr: *const u16, vars: &[(&str, &str)]) -> Vec<u16> {
    let mut block = Vec::new();
    let mut i = 0_isize;
    // SAFETY: the caller guarantees `ptr` is a double-null-terminated block, so every
    // offset read before the terminating pair is found is in bounds.
    unsafe {
        loop {
            let c = *ptr.offset(i);
            let n = *ptr.offset(i + 1);
            block.push(c);
            if c == 0 && n == 0 {
                break;
            }
            i += 1;
        }
    }
    for (k, v) in vars {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}
