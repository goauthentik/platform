use eyre::Result;

use crate::state::SessionRecord;

/// Terminates the process associated with an expired session. Linux sends
/// SIGTERM then SIGKILL (ported from `terminate_linux.go`); Windows logs off the
/// Terminal Services session a credential provider sign-in opened (see `wts`), or
/// calls `TerminateProcess` on a recorded pid. Untested on Windows.
#[cfg_attr(
    target_os = "linux",
    expect(unsafe_code, reason = "signals the session process via libc::kill")
)]
#[cfg_attr(
    not(target_os = "linux"),
    expect(clippy::unused_async, reason = "only the Linux path awaits")
)]
pub(super) async fn terminate_session(session: &SessionRecord) -> Result<()> {
    if let Some(socket) = &session.local_socket {
        let _ = std::fs::remove_file(socket);
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(pid) = session.pid {
            let pid = libc::pid_t::try_from(pid)?;
            // SAFETY: kill(2) takes no pointers and has no memory-safety preconditions.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            // SAFETY: as above; signal 0 only probes for existence.
            let still_alive = unsafe { libc::kill(pid, 0) } == 0_i32;
            if still_alive {
                // SAFETY: as above.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(session_id) = session.wts_session_id {
            use super::wts::{WtsQuery as _, may_log_off, sys};
            // Windows reuses session IDs and pids: only log off while the session is
            // still this user's, with the same winlogon.exe as at logon. `pid` is that
            // winlogon.exe here, so it is never terminated itself.
            let user = sys::Windows.session_user(session_id);
            let process = session.pid.and_then(|pid| sys::Windows.process(pid));
            if may_log_off(session, user.as_ref(), process) {
                tracing::info!(session_id, user = session.username, "logging off session");
                sys::log_off(session_id)?;
            } else {
                tracing::warn!(
                    session_id,
                    user = session.username,
                    ?user,
                    ?process,
                    "expired session can't be confirmed as this sign-in's, not logging off"
                );
            }
        } else if let Some(pid) = session.pid {
            terminate_pid(pid);
        }
    }

    Ok(())
}

#[cfg(target_os = "windows")]
#[expect(unsafe_code, reason = "terminates the session process via Win32")]
fn terminate_pid(pid: u32) {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
    };

    // SAFETY: `handle` is only used after `OpenProcess` succeeded and is closed exactly once.
    unsafe {
        match OpenProcess(PROCESS_TERMINATE, false, pid) {
            Ok(handle) => {
                if let Err(e) = TerminateProcess(handle, 1) {
                    tracing::warn!(pid, "failed to terminate process: {e}");
                }
                let _ = CloseHandle(handle);
            }
            Err(e) => tracing::warn!(pid, "failed to open process for termination: {e}"),
        }
    }
}
