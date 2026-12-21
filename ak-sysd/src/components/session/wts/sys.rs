//! Terminal Services calls for [`super`].
#![expect(unsafe_code, reason = "Terminal Services session and process FFI")]

use eyre::Result;
use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME},
        Security::{IsWellKnownSid, WinLocalSystemSid},
        System::{
            RemoteDesktop::{
                ProcessIdToSessionId, WTS_CONNECTSTATE_CLASS, WTS_CURRENT_SERVER_HANDLE,
                WTS_INFO_CLASS, WTS_PROCESS_INFOW, WTSActive, WTSConnectState, WTSDisconnected,
                WTSDomainName, WTSEnumerateProcessesW, WTSFreeMemory, WTSLogoffSession,
                WTSQuerySessionInformationW, WTSUserName,
            },
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    },
    core::PWSTR,
};

use super::{ProcessStamp, WtsQuery, WtsUser};

/// The process that lives exactly as long as a session; Windows starts one per session.
const ANCHOR_PROCESS: &str = "winlogon.exe";

/// [`WtsQuery`] against this machine.
pub(in crate::components::session) struct Windows;

impl WtsQuery for Windows {
    /// Only an active or disconnected session (an RDP session left open) has someone
    /// logged on; one at the logon screen or being torn down doesn't.
    fn session_user(&self, session_id: u32) -> Option<WtsUser> {
        let state = query(session_id, WTSConnectState, |buf, len| {
            let size = usize::try_from(len).ok()?;
            (size >= size_of::<WTS_CONNECTSTATE_CLASS>()).then(|| {
                // SAFETY: Windows returned at least that many bytes for this class,
                // which holds one WTS_CONNECTSTATE_CLASS.
                unsafe { buf.0.cast::<WTS_CONNECTSTATE_CLASS>().read_unaligned() }
            })
        })?;
        if state != WTSActive && state != WTSDisconnected {
            return None;
        }
        let name = query_string(session_id, WTSUserName)?;
        if name.is_empty() {
            return None;
        }
        let domain = query_string(session_id, WTSDomainName).unwrap_or_default();
        Some(WtsUser { name, domain })
    }

    /// Only a `winlogon.exe` running as SYSTEM counts, so a user can't plant one, and
    /// only when there is exactly one in the session.
    fn session_anchor(&self, session_id: u32) -> Option<ProcessStamp> {
        let mut info: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
        let mut count = 0_u32;
        // SAFETY: `info` and `count` are live out-params; the current-server handle needs
        // no opening or closing.
        let listed = unsafe {
            WTSEnumerateProcessesW(
                Some(WTS_CURRENT_SERVER_HANDLE),
                0,
                1,
                &raw mut info,
                &raw mut count,
            )
        };
        if let Err(e) = listed {
            tracing::debug!("WTSEnumerateProcessesW failed: {e}");
            return None;
        }
        if info.is_null() {
            return None;
        }
        let pids: Vec<u32> = {
            // SAFETY: on success `info` points to `count` initialized entries, read only
            // before the single `WTSFreeMemory` below.
            let processes = unsafe {
                std::slice::from_raw_parts(info, usize::try_from(count).unwrap_or_default())
            };
            processes
                .iter()
                .filter(|p| p.SessionId == session_id)
                .filter(|p| {
                    // SAFETY: the name is a NUL-terminated UTF-16 string owned by `info`.
                    !p.pProcessName.is_null()
                        && unsafe { p.pProcessName.to_string() }
                            .is_ok_and(|n| n.eq_ignore_ascii_case(ANCHOR_PROCESS))
                })
                .filter(|p| {
                    // SAFETY: the SID is owned by `info`, which is still alive.
                    !p.pUserSid.is_invalid()
                        && unsafe { IsWellKnownSid(p.pUserSid, WinLocalSystemSid) }.as_bool()
                })
                .map(|p| p.ProcessId)
                .collect()
        };
        // SAFETY: `info` came from the successful call above and is not used after this.
        unsafe {
            WTSFreeMemory(info.cast());
        }
        let [pid] = pids.as_slice() else {
            tracing::debug!(session_id, found = pids.len(), "no single winlogon.exe");
            return None;
        };
        self.process(*pid)
    }

    fn process(&self, pid: u32) -> Option<ProcessStamp> {
        let mut session_id = 0_u32;
        // SAFETY: `session_id` is a live out-param.
        unsafe { ProcessIdToSessionId(pid, &raw mut session_id) }.ok()?;
        // SAFETY: takes no pointers; the handle is closed below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let (mut created, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: `handle` is a live process handle and the FILETIME's live out-params.
        let timed = unsafe {
            GetProcessTimes(
                handle,
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            )
        };
        // SAFETY: `handle` came from `OpenProcess` above and is not used after this.
        let _ = unsafe { CloseHandle(handle) };
        timed.ok()?;
        let ticks = u64::from(created.dwHighDateTime) << 32_u32 | u64::from(created.dwLowDateTime);
        let started_at = i64::try_from(ticks).ok()?;
        Some(ProcessStamp {
            pid,
            session_id,
            started_at,
        })
    }
}

/// Logs `session_id` off, without waiting for it to finish.
pub(in crate::components::session) fn log_off(session_id: u32) -> Result<()> {
    // SAFETY: takes no pointers; the current-server handle needs no opening or closing.
    unsafe { WTSLogoffSession(Some(WTS_CURRENT_SERVER_HANDLE), session_id, false) }
        .map_err(|e| eyre::eyre!("WTSLogoffSession({session_id}) failed: {e}"))
}

fn query_string(session_id: u32, class: WTS_INFO_CLASS) -> Option<String> {
    query(session_id, class, |buf, _| {
        // SAFETY: for string classes Windows returns a NUL-terminated UTF-16 string.
        unsafe { buf.to_string() }.ok()
    })
}

/// Calls `WTSQuerySessionInformationW` and hands the buffer and its length in bytes to
/// `read` before freeing it.
fn query<T>(
    session_id: u32,
    class: WTS_INFO_CLASS,
    read: impl FnOnce(PWSTR, u32) -> Option<T>,
) -> Option<T> {
    let mut buf = PWSTR::null();
    let mut len = 0_u32;
    // SAFETY: `buf` and `len` are live out-params; the current-server handle needs no
    // opening or closing.
    let queried = unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session_id,
            class,
            &raw mut buf,
            &raw mut len,
        )
    };
    if let Err(e) = queried {
        tracing::debug!(
            session_id,
            ?class,
            "WTSQuerySessionInformationW failed: {e}"
        );
        return None;
    }
    if buf.is_null() {
        return None;
    }
    let value = read(buf, len);
    // SAFETY: `buf` came from the successful call above and is not used after this.
    unsafe {
        WTSFreeMemory(buf.0.cast());
    }
    value
}
