//! Finds the real `ak_browser.exe` window while `Connect` is still blocked on
//! it.
//!
//! `Connect` does not return until the window is gone, so anything asserted
//! about it has to be seen from another thread. Windows belong to a desktop
//! rather than a thread, and under `CPUS_CREDUI` the child is spawned into this
//! same session, so any thread here can see it.
#![expect(unsafe_code, reason = "Win32 window enumeration FFI")]

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
    UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible,
    },
};
use windows_core::{BOOL, PWSTR};

/// What the sign-in window looked like the first time it was seen.
#[derive(Debug, Clone, Copy)]
pub struct Observation {
    pub extended_style: u32,
    pub appeared_after: Duration,
}

/// Reports the first sighting of `ak_browser.exe`'s window, or `None` after
/// `timeout`.
pub fn watch(timeout: Duration) -> mpsc::Receiver<Option<Observation>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let started = Instant::now();
        let found = loop {
            if let Some(hwnd) = find() {
                // SAFETY: plain query on a window handle; a handle that has since
                // been destroyed just makes the call return 0.
                let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
                break Some(Observation {
                    // Extended styles are a 32-bit `DWORD` widened to `LONG_PTR`.
                    extended_style: u32::try_from(style).unwrap_or_default(),
                    appeared_after: started.elapsed(),
                });
            }
            if started.elapsed() >= timeout {
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let _ = tx.send(found);
    });
    rx
}

struct Search {
    found: isize,
}

/// The visible sign-in window of an `ak_browser.exe`.
///
/// Matched on the title rather than on enumeration order: the window is only
/// revealed seconds after the spawn, and the `WebView2` helper that beats it to
/// the desktop is neither message-only nor zero-size, so the visibility and
/// size filters do not rule that one out.
#[expect(
    clippy::as_conversions,
    reason = "`LPARAM` carries a pointer to `search`"
)]
fn find() -> Option<HWND> {
    let mut search = Search { found: 0 };
    // Reports failure when the callback stops the walk early — which is what a
    // match does — so `found` is the answer rather than the result.
    // SAFETY: `visit` only dereferences `lparam` as the `Search` it points to,
    // and `search` outlives the synchronous `EnumWindows` walk.
    let _ = unsafe {
        EnumWindows(
            Some(visit),
            LPARAM(std::ptr::from_mut(&mut search) as isize),
        )
    };
    (search.found != 0).then_some(HWND(search.found as *mut std::ffi::c_void))
}

#[expect(clippy::as_conversions, reason = "`LPARAM` and `HWND` plumbing")]
unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `find` passes a pointer to a live, exclusively borrowed `Search`
    // as `lparam` for the duration of `EnumWindows`.
    let search = unsafe { &mut *(lparam.0 as *mut Search) };

    // SAFETY: `hwnd` comes from `EnumWindows`; a stale handle only yields false.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return true.into();
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is a local out-parameter that outlives the call.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_err()
        || rect.right <= rect.left
        || rect.bottom <= rect.top
    {
        return true.into();
    }

    let mut title = [0_u16; 128];
    // SAFETY: `title` is a local buffer; the slice carries its length.
    let len = unsafe { GetWindowTextW(hwnd, &mut title) };
    if len <= 0_i32
        || String::from_utf16_lossy(utf16_prefix(&title, len)) != ak_ee_wcp_wire::WINDOW_TITLE
    {
        return true.into();
    }

    let mut pid = 0_u32;
    // SAFETY: `pid` is a local out-parameter that outlives the call.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
    }
    if !is_browser_host(pid) {
        return true.into();
    }

    search.found = hwnd.0 as isize;
    false.into()
}

fn is_browser_host(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: plain call with by-value arguments; the handle is closed below.
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };

    let mut buf = [0_u16; 512];
    let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    // SAFETY: `process` is open, `buf` is writable for `len` `u16`s, and `len`
    // is a local in/out parameter; all outlive the call.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &raw mut len,
        )
    };
    // SAFETY: `process` was opened above and is not used after this.
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(process);
    }
    if named.is_err() {
        return false;
    }

    String::from_utf16_lossy(utf16_prefix(&buf, len))
        .to_ascii_lowercase()
        .ends_with("ak_browser.exe")
}

/// The first `len` units of a buffer a Win32 call filled in, empty if `len` is out of range.
fn utf16_prefix<L: TryInto<usize>>(buf: &[u16], len: L) -> &[u16] {
    len.try_into()
        .ok()
        .and_then(|len| buf.get(..len))
        .unwrap_or_default()
}
