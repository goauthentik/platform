//! Shell integration: notifications, URLs, the clipboard and the app icon.
#![expect(unsafe_code, reason = "Win32 FFI")]

use eyre::{Result, eyre};
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
        UI::{
            Shell::{SetCurrentProcessExplicitAppUserModelID, ShellExecuteW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{HSTRING, w},
};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

#[cfg(debug_assertions)]
pub(crate) const APP_ID: &str = "io.goauthentik.platform.dev.agent.desktop";
#[cfg(not(debug_assertions))]
pub(crate) const APP_ID: &str = "io.goauthentik.platform.agent.desktop";

#[cfg(debug_assertions)]
pub(crate) const APP_NAME: &str = "authentik Agent (Dev)";
#[cfg(not(debug_assertions))]
pub(crate) const APP_NAME: &str = "authentik Agent";

const ICON: &[u8] = include_bytes!("../../../vpkg/windows/resources/icon.ico");

/// The tray and the window take the icon as a file.
pub(crate) fn icon_path() -> Result<String> {
    let path = ak_platform::paths::xdg_data_path("ak-agent-desktop.ico")?;
    if std::fs::read(&path).ok().as_deref() != Some(ICON) {
        if let Some(dir) = std::path::Path::new(&path).parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, ICON)?;
    }
    Ok(path)
}

/// Unpackaged apps need their app ID registered for toasts to show with a name and icon.
pub(crate) fn register_app_id(icon: &str) -> Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))?;
    key.set_value("DisplayName", &APP_NAME)?;
    key.set_value("IconUri", &icon)?;
    // SAFETY: the HSTRING outlives the call, which copies it.
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID))?;
    }
    Ok(())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(crate) fn notify(title: &str, body: &str) -> Result<()> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding \
         template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        xml_escape(title),
        xml_escape(body)
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?.Show(&toast)?;
    Ok(())
}

/// Opens a URL, or any URI with a registered handler, the way the shell does.
pub(crate) fn open_url(url: &str) {
    // SAFETY: all strings are live for the call; the result is only inspected as a number.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // Values up to 32 are errors.
    if result.0.addr() <= 32 {
        tracing::warn!("failed to open {url}");
    }
}

pub(crate) fn copy_text(text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let size = size_of_val(wide.as_slice());
    // SAFETY: the clipboard is opened and closed here; the global memory is sized for `wide`,
    // and it belongs to the clipboard once `SetClipboardData` succeeds.
    unsafe {
        OpenClipboard(None)?;
        let result = (|| -> Result<()> {
            EmptyClipboard()?;
            let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, size)?;
            let ptr = GlobalLock(mem).cast::<u16>();
            if ptr.is_null() {
                _ = GlobalFree(Some(mem));
                return Err(eyre!("failed to lock clipboard memory"));
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            _ = GlobalUnlock(mem);
            if let Err(e) = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(mem.0))) {
                _ = GlobalFree(Some(mem));
                return Err(e.into());
            }
            Ok(())
        })();
        _ = CloseClipboard();
        result
    }
}
