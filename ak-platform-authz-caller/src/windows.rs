//! Authenticode signatures and executable icons.
//!
//! Untested locally (no Windows toolchain on the dev Macs); CI compiles it.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use base64::Engine as _;
use windows::Win32::Foundation::{HLOCAL, HWND, LocalFree};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, ReleaseDC,
};
use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::Win32::Security::{LookupAccountSidW, PSID, SID_NAME_USE};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::{PCWSTR, PWSTR};

use super::{CallerApp, CodeSignature};

const ICON_SIZE: u32 = 64;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The file's embedded Authenticode signature. `None` when it has none.
// ponytail: embedded signatures only. Catalog-signed system binaries (e.g.
// System32\OpenSSH\ssh.exe) come back unsigned; add a CryptCATAdmin lookup
// if those matter.
pub(crate) fn signature(exe: &Path) -> Option<CodeSignature> {
    let path = wide(exe);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            &mut data as *mut _ as *mut c_void,
        )
    };
    let signer = unsafe { signer_name(&data) };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            &mut data as *mut _ as *mut c_void,
        )
    };

    // No signer at all means unsigned (TRUST_E_NOSIGNATURE and friends).
    if status != 0 && signer.is_none() {
        return None;
    }
    Some(CodeSignature {
        valid: status == 0,
        identifier: None,
        team_id: None,
        signer,
    })
}

/// Display name of the leaf signing certificate, while the state is open.
unsafe fn signer_name(data: &WINTRUST_DATA) -> Option<String> {
    let prov = unsafe { WTHelperProvDataFromStateData(data.hWVTStateData) };
    if prov.is_null() {
        return None;
    }
    let sgnr = unsafe { WTHelperGetProvSignerFromChain(prov, 0, false, 0) };
    if sgnr.is_null() || unsafe { (*sgnr).csCertChain } == 0 {
        return None;
    }
    let cert = unsafe { (*(*sgnr).pasCertChain).pCert };
    if cert.is_null() {
        return None;
    }
    let mut buf = [0u16; 256];
    let n =
        unsafe { CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut buf)) }
            as usize;
    // n counts the trailing NUL; 1 means an empty name.
    (n > 1).then(|| String::from_utf16_lossy(&buf[..n - 1]))
}

/// Name from the version resource and the executable's icon.
pub(crate) fn enrich(mut app: CallerApp) -> CallerApp {
    if let Some(name) = display_name(&app.path) {
        app.name = name;
    }
    let path = app.path.clone();
    app.icon = super::cached_icon(&path.to_string_lossy(), || icon(&path));
    app
}

/// `FileDescription`, else `ProductName`, from the executable's version
/// resource, e.g. "Visual Studio Code" for `Code.exe`.
fn display_name(exe: &Path) -> Option<String> {
    let path = wide(exe);
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    unsafe {
        GetFileVersionInfoW(
            PCWSTR(path.as_ptr()),
            None,
            size,
            data.as_mut_ptr() as *mut c_void,
        )
    }
    .ok()?;

    // Each translation is a DWORD: language in the low word, code page in
    // the high one. Fall back to US English/Unicode, which most files use.
    let mut translations: Vec<(u16, u16)> = query(&data, "\\VarFileInfo\\Translation")
        .map(|(ptr, bytes)| {
            let words =
                unsafe { std::slice::from_raw_parts(ptr as *const u16, bytes as usize / 2) };
            words.chunks_exact(2).map(|w| (w[0], w[1])).collect()
        })
        .unwrap_or_default();
    translations.push((0x0409, 0x04b0));

    for key in ["FileDescription", "ProductName"] {
        for (lang, cp) in &translations {
            let sub = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{key}");
            let Some((ptr, chars)) = query(&data, &sub) else {
                continue;
            };
            let value = unsafe { std::slice::from_raw_parts(ptr as *const u16, chars as usize) };
            let value = String::from_utf16_lossy(value);
            let value = value.trim_end_matches('\0').trim();
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Pointer into `data` and length (bytes for binary values, UTF-16 units
/// for strings) of a version resource value.
fn query(data: &[u8], sub_block: &str) -> Option<(*const c_void, u32)> {
    let sub: Vec<u16> = sub_block.encode_utf16().chain(Some(0)).collect();
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let found = unsafe {
        VerQueryValueW(
            data.as_ptr() as *const c_void,
            PCWSTR(sub.as_ptr()),
            &mut ptr,
            &mut len,
        )
    };
    (found.as_bool() && !ptr.is_null() && len > 0).then_some((ptr as *const c_void, len))
}

/// `DOMAIN\user` for a string SID like `S-1-5-18`. Unlike sysinfo's user
/// list this also resolves domain and system accounts.
pub(crate) fn account_name(sid: &str) -> Option<String> {
    let wide_sid: Vec<u16> = sid.encode_utf16().chain(Some(0)).collect();
    let mut psid = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(wide_sid.as_ptr()), &mut psid) }.ok()?;
    let mut name = [0u16; 256];
    let mut domain = [0u16; 256];
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    let found = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            psid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
    };
    unsafe { LocalFree(Some(HLOCAL(psid.0))) };
    found.ok()?;
    // On success the lengths exclude the trailing NUL.
    let name = String::from_utf16_lossy(&name[..name_len as usize]);
    let domain = String::from_utf16_lossy(&domain[..domain_len as usize]);
    Some(if domain.is_empty() {
        name
    } else {
        format!("{domain}\\{name}")
    })
}

/// The executable's main icon as a PNG data URL.
fn icon(exe: &Path) -> Option<String> {
    let path = wide(exe);
    let mut hicon = HICON::default();
    unsafe {
        SHDefExtractIconW(
            PCWSTR(path.as_ptr()),
            0,
            0,
            Some(&mut hicon),
            None,
            ICON_SIZE,
        )
    }
    .ok()?;
    if hicon.is_invalid() {
        return None;
    }
    let rgba = unsafe { icon_rgba(hicon) };
    let _ = unsafe { DestroyIcon(hicon) };
    let rgba = rgba?;

    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, ICON_SIZE, ICON_SIZE);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().ok()?.write_image_data(&rgba).ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out)
    ))
}

unsafe fn icon_rgba(hicon: HICON) -> Option<Vec<u8>> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON_SIZE as i32,
            // Negative: top-down rows, as PNG wants them.
            biHeight: -(ICON_SIZE as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; (ICON_SIZE * ICON_SIZE * 4) as usize];
    let dc = unsafe { GetDC(None) };
    let rows = unsafe {
        GetDIBits(
            dc,
            info.hbmColor,
            0,
            ICON_SIZE,
            Some(px.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    unsafe {
        ReleaseDC(None, dc);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    if rows != ICON_SIZE as i32 {
        return None;
    }
    // Old-style icons carry no alpha; treat them as opaque.
    let opaque = px.chunks_exact(4).all(|p| p[3] == 0);
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2); // BGRA -> RGBA
        if opaque {
            p[3] = 255;
        }
    }
    Some(px)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: &str = r"C:\Windows\System32\cmd.exe";

    #[test]
    fn reads_version_info() {
        assert_eq!(
            display_name(Path::new(CMD)).as_deref(),
            Some("Windows Command Processor")
        );
        assert!(display_name(Path::new(r"C:\does\not\exist.exe")).is_none());
    }

    #[test]
    fn resolves_system_account() {
        assert_eq!(
            account_name("S-1-5-18").as_deref(),
            Some(r"NT AUTHORITY\SYSTEM")
        );
    }

    #[test]
    fn extracts_icon() {
        let icon = icon(Path::new(CMD)).expect("cmd.exe has an icon");
        assert!(icon.starts_with("data:image/png;base64,"));
    }
}
