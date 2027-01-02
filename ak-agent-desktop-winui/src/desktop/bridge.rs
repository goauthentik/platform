//! A message-only window on the UI thread. Reactor's application root only takes messages on
//! its own thread, so other threads queue them here and post a wake-up. A second instance of
//! the app finds this window and hands its arguments over with `WM_COPYDATA`.
#![expect(unsafe_code, reason = "Win32 FFI")]

use std::{
    cell::RefCell,
    sync::mpsc::{Sender, channel},
    time::{Duration, Instant},
};

use eyre::{Result, eyre};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, FindWindowExW, HWND_MESSAGE, PostMessageW,
            RegisterClassW, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_COPYDATA,
            WNDCLASSW,
        },
    },
    core::{HSTRING, PCWSTR},
};
use windows_reactor::LocalSender;

use crate::desktop::platform::APP_ID;

/// Marks our `WM_COPYDATA`, so other data sent to the window is ignored.
const COPYDATA_ARGS: usize = 0x616b_6172;

type ArgsHandler = Box<dyn Fn(Vec<String>)>;

thread_local! {
    static DRAIN: RefCell<Option<Box<dyn Fn()>>> = RefCell::new(None);
    static ON_ARGS: RefCell<Option<ArgsHandler>> = RefCell::new(None);
}

fn class_name() -> HSTRING {
    HSTRING::from(format!("{APP_ID}.bridge"))
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP => {
            DRAIN.with_borrow(|d| d.as_ref().map(|d| d()));
            LRESULT(0)
        }
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA, lparam points to a COPYDATASTRUCT valid during the call.
            let data = unsafe {
                &*std::ptr::with_exposed_provenance::<COPYDATASTRUCT>(lparam.0.cast_unsigned())
            };
            if data.dwData != COPYDATA_ARGS || data.lpData.is_null() {
                return LRESULT(0);
            }
            let len = usize::try_from(data.cbData).unwrap_or_default();
            // SAFETY: the sender guarantees `cbData` bytes at `lpData` for the call.
            let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), len) };
            let args = String::from_utf8_lossy(bytes)
                .split('\n')
                .map(str::to_owned)
                .collect();
            ON_ARGS.with_borrow(|f| f.as_ref().map(|f| f(args)));
            LRESULT(1)
        }
        // SAFETY: default handling of a message for our own window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Queues messages for the UI thread from any thread.
pub(crate) struct Bridge<M> {
    tx: Sender<M>,
    hwnd: usize,
}

impl<M> Clone for Bridge<M> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            hwnd: self.hwnd,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.tx.clone_from(&source.tx);
        self.hwnd = source.hwnd;
    }
}

impl<M: 'static> Bridge<M> {
    /// Creates the window; call on the UI thread. `on_args` gets a second instance's arguments.
    pub(crate) fn new(
        sender: LocalSender<M>,
        on_args: impl Fn(Vec<String>) + 'static,
    ) -> Result<Self> {
        let (tx, rx) = channel::<M>();
        DRAIN.set(Some(Box::new(move || {
            while let Ok(m) = rx.try_recv() {
                _ = sender.send(m);
            }
        })));
        ON_ARGS.set(Some(Box::new(on_args)));
        let class = class_name();
        // SAFETY: registers and creates a window of our own class; `class` outlives both calls.
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            if RegisterClassW(&raw const wc) == 0 {
                return Err(eyre!("failed to register bridge window class"));
            }
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                &class,
                &class,
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance.into()),
                None,
            )?
        };
        Ok(Self {
            tx,
            hwnd: hwnd.0.addr(),
        })
    }
}

impl<M: Send> Bridge<M> {
    /// False once the app has exited.
    pub(crate) fn send(&self, message: M) -> bool {
        if self.tx.send(message).is_err() {
            return false;
        }
        let hwnd = HWND(std::ptr::without_provenance_mut(self.hwnd));
        // SAFETY: posting to a window handle is safe even if the window is gone.
        unsafe { PostMessageW(Some(hwnd), WM_APP, WPARAM(0), LPARAM(0)) }.is_ok()
    }
}

/// If another instance runs, hands it `args` and returns true; this instance should then exit.
pub(crate) fn forward_to_running(args: &[String]) -> bool {
    let mutex = HSTRING::from(format!("Local\\{APP_ID}.instance"));
    // SAFETY: the mutex stays open for the life of the process, marking it as the running one.
    let created = unsafe { CreateMutexW(None, true, &mutex) };
    // SAFETY: reads the calling thread's last error, set by CreateMutexW.
    if created.is_ok() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return false;
    }
    let payload = args.join("\n");
    let class = class_name();
    // The running instance may still be starting up.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        // SAFETY: plain lookup of a message-only window by class name.
        if let Ok(hwnd) = unsafe { FindWindowExW(Some(HWND_MESSAGE), None, &class, None) } {
            let data = COPYDATASTRUCT {
                dwData: COPYDATA_ARGS,
                cbData: u32::try_from(payload.len()).unwrap_or_default(),
                lpData: payload.as_ptr().cast_mut().cast(),
            };
            // SAFETY: `data` and `payload` live until SendMessageW returns.
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_COPYDATA,
                    None,
                    Some(LPARAM((&raw const data).expose_provenance().cast_signed())),
                );
            }
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    tracing::warn!("another instance holds the lock but has no window, starting anyway");
    false
}
