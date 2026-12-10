//! Getting the sign-in window in front of `LogonUI`.
//!
//! Z-order and input focus are separate problems, and conflating them is what
//! left the window behind `LogonUI` on every logon but the first. Z-order is
//! settled outright by `SetWindowPos(HWND_TOPMOST, .., SWP_NOACTIVATE)`, which
//! no foreground rule applies to. Focus is a race a freshly spawned process
//! routinely loses, so it gets the bounded retry below — and `credprovider`
//! pushing from inside `LogonUI`, which is the side that can win it.
//!
//! The retries run on their own thread so a stuck renderer cannot swallow the
//! schedule; all three calls may target another thread's window.
#![expect(unsafe_code, reason = "Win32 window-management FFI")]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        BringWindowToTop, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW,
        GetWindowThreadProcessId, HWND_TOPMOST, IsWindow, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetForegroundWindow, SetWindowPos, WS_EX_TOPMOST,
    },
};

/// Milliseconds to wait before each re-activation attempt. Front-loaded
/// because what this exists for is losing the foreground to a `LogonUI` repaint
/// that settles in a few hundred milliseconds, and finite because a window
/// nobody is fighting over should stop being fought over.
const RETRY_SCHEDULE_MS: [u64; 5] = [150, 400, 900, 1800, 3000];

/// The delay before retry `attempt`, 0-based, or `None` once spent.
fn retry_delay_ms(attempt: u32) -> Option<u64> {
    RETRY_SCHEDULE_MS
        .get(usize::try_from(attempt).ok()?)
        .copied()
}

/// A window that holds focus needs nothing more, and one that is gone must not
/// be touched again.
fn next_retry(active: bool, closed: bool, attempt: u32) -> Option<u64> {
    if active || closed {
        return None;
    }
    retry_delay_ms(attempt)
}

/// The process owning the foreground window on this thread's desktop — the one
/// thing that separates never taking focus from having it taken straight back.
pub(crate) fn foreground_pid() -> Option<u32> {
    // SAFETY: takes no arguments; a null result is handled below.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid out-parameter for the duration of the call; a stale
    // `hwnd` makes the call fail and leave it at zero.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
    }
    (pid != 0).then_some(pid)
}

fn is_active(hwnd: HWND) -> bool {
    // SAFETY: takes no arguments; the result is only compared.
    (unsafe { GetForegroundWindow() }) == hwnd
}

fn is_closed(hwnd: HWND) -> bool {
    // SAFETY: `IsWindow` exists to be called with handles that may be stale.
    !unsafe { IsWindow(Some(hwnd)) }.as_bool()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "extended styles are a 32-bit DWORD returned widened to LONG_PTR"
)]
fn is_topmost(hwnd: HWND) -> bool {
    // SAFETY: reads a window attribute; a stale `hwnd` yields 0, not UB.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    ex_style & WS_EX_TOPMOST.0 != 0
}

/// `LogonUI` is topmost too, so being in the band is not the same as being at
/// the top of it: re-asserting `HWND_TOPMOST` only matters if the window has
/// dropped out of the band, and `BringWindowToTop` is what re-raises within it.
fn push(hwnd: HWND) {
    if !is_topmost(hwnd) {
        // SAFETY: plain handle and flag arguments; a stale `hwnd` makes the call
        // fail with an error rather than touch memory.
        let placed = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
        if let Err(e) = placed {
            log::warn!("could not put the sign-in window back in the topmost band: {e}");
        }
    }
    // SAFETY: handle-only call; a stale `hwnd` just fails.
    let _ = unsafe { BringWindowToTop(hwnd) };
    // SAFETY: handle-only call; a stale `hwnd` just fails.
    let _ = unsafe { SetForegroundWindow(hwnd) };
}

/// Runs the retry ladder against `hwnd` on its own thread until the window
/// holds the foreground, is closed, or the schedule runs out.
///
/// `hwnd` is an integer because `HWND` is not `Send`; the window belongs to a
/// desktop rather than a thread, so the handle is valid here either way.
/// `ever_activated`, fed by the app's `Focused` events, separates "never took
/// focus" from "took it and lost it again" — same symptom, different fixes.
pub(crate) fn watch(hwnd: isize, ever_activated: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        #[expect(
            clippy::as_conversions,
            reason = "rebuilding the HWND the caller flattened to cross threads"
        )]
        let hwnd = HWND(hwnd as *mut std::ffi::c_void);
        let mut attempt = 0_u32;

        while let Some(delay) = next_retry(is_active(hwnd), is_closed(hwnd), attempt) {
            std::thread::sleep(std::time::Duration::from_millis(delay));

            if is_closed(hwnd) {
                return;
            }
            if is_active(hwnd) {
                log::info!("sign-in window holds the foreground after {attempt} retries");
                return;
            }

            log::info!(
                "sign-in window still not focused, retry {attempt}: {}",
                describe(hwnd)
            );
            push(hwnd);
            attempt += 1;
        }

        // A warning rather than an info: the window is on top and readable, so
        // someone will type into it.
        if !is_closed(hwnd) && !is_active(hwnd) && !ever_activated.load(Ordering::SeqCst) {
            log::warn!(
                "sign-in window is visible but never took focus — keystrokes are going elsewhere: \
                 {}",
                describe(hwnd)
            );
        }
    });
}

fn describe(hwnd: HWND) -> String {
    format!(
        "handle={:?} active={} always_on_top={} foreground_pid={:?}",
        hwnd.0,
        is_active(hwnd),
        is_topmost(hwnd),
        foreground_pid(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A schedule that never ran out would poke at the foreground for as long
    /// as the sign-in window is open.
    #[test]
    fn the_retry_schedule_terminates_and_never_busy_loops() {
        let delays: Vec<u64> = (0..).map_while(retry_delay_ms).collect();

        assert_eq!(delays.len(), RETRY_SCHEDULE_MS.len());
        assert!(delays.windows(2).all(|w| w[0] < w[1]), "{delays:?}");
        assert!(delays.first().is_some_and(|d| *d > 0), "{delays:?}");
    }

    /// Re-activating a closed window uses a handle the watcher outlived.
    #[test]
    fn no_retry_once_active_or_closed() {
        assert_eq!(next_retry(true, false, 0), None, "already active");
        assert_eq!(next_retry(false, true, 0), None, "already closed");
        assert_eq!(next_retry(false, false, 0), Some(RETRY_SCHEDULE_MS[0]));
    }

    #[test]
    fn retries_stop_when_the_schedule_runs_out() {
        let last = RETRY_SCHEDULE_MS.len() as u32 - 1;
        assert!(next_retry(false, false, last).is_some());
        assert_eq!(next_retry(false, false, last + 1), None);
    }
}
