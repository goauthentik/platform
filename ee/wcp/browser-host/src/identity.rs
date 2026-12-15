//! One diagnostic: which account and SID this process's token carries. This
//! process runs as either SYSTEM or the dedicated service account
//! (`BROWSER_PRIVILEGE.md`), and which one is worth having in the log rather
//! than needing a correlated capture on the far end.

use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, LookupAccountSidW,
            SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
    core::{PCWSTR, PWSTR},
};

/// `"DOMAIN\name (S-1-5-...)"`, or a placeholder naming the step that failed:
/// each can fail independently and each says something different about what is
/// actually running.
#[expect(unsafe_code, reason = "process token FFI")]
pub(crate) fn current_token_identity() -> String {
    // SAFETY: every out-parameter below is a local that outlives its call, buffer
    // lengths are passed alongside their buffers, the SID read from `buf` is only
    // used while `buf` is alive, and `wide_sid` is read only after
    // `ConvertSidToStringSidW` succeeded and freed exactly once.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token).is_err() {
            return "<could not open process token>".to_owned();
        }

        let mut buf = [0_u8; 256];
        let mut ret_len = 0_u32;
        let got_user = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            u32::try_from(buf.len()).unwrap_or_default(),
            &raw mut ret_len,
        );

        let identity = if got_user.is_ok() {
            let sid = buf.as_ptr().cast::<TOKEN_USER>().read_unaligned().User.Sid;

            let mut name = [0_u16; 256];
            let mut name_len = u32::try_from(name.len()).unwrap_or_default();
            let mut domain = [0_u16; 256];
            let mut domain_len = u32::try_from(domain.len()).unwrap_or_default();
            let mut use_ = SID_NAME_USE::default();
            let account = if LookupAccountSidW(
                PCWSTR::null(),
                sid,
                Some(PWSTR(name.as_mut_ptr())),
                &raw mut name_len,
                Some(PWSTR(domain.as_mut_ptr())),
                &raw mut domain_len,
                &raw mut use_,
            )
            .is_ok()
            {
                format!(
                    "{}\\{}",
                    String::from_utf16_lossy(
                        usize::try_from(domain_len)
                            .ok()
                            .and_then(|l| domain.get(..l))
                            .unwrap_or_default()
                    ),
                    String::from_utf16_lossy(
                        usize::try_from(name_len)
                            .ok()
                            .and_then(|l| name.get(..l))
                            .unwrap_or_default()
                    )
                )
            } else {
                "<could not resolve the token's account name>".to_owned()
            };

            let sid_string = {
                let mut wide_sid = PWSTR(std::ptr::null_mut());
                if ConvertSidToStringSidW(sid, &raw mut wide_sid).is_ok() {
                    let s = String::from_utf16_lossy(wide_sid.as_wide());
                    let _ = windows::Win32::Foundation::LocalFree(Some(
                        windows::Win32::Foundation::HLOCAL(wide_sid.0.cast::<c_void>()),
                    ));
                    s
                } else {
                    "<could not render the SID as a string>".to_owned()
                }
            };

            format!("{account} ({sid_string})")
        } else {
            "<could not read the token's user>".to_owned()
        };

        let _ = CloseHandle(token);
        identity
    }
}
