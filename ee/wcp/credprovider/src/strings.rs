#![expect(unsafe_code, reason = "CoTaskMem allocation FFI")]

use windows::{Win32::System::Com::CoTaskMemAlloc, core::PWSTR};

/// Allocates a NUL-terminated wide string with `CoTaskMemAlloc` so it can be
/// handed back to `LogonUI` through an out-param, which `LogonUI` then frees with
/// `CoTaskMemFree`.
pub(crate) fn cotask_pwstr(s: &str) -> PWSTR {
    let wide = crate::syscalls::wide(s);
    // SAFETY: plain allocation; the result is checked for null below.
    let ptr = unsafe { CoTaskMemAlloc(wide.len() * 2) }.cast::<u16>();
    if ptr.is_null() {
        return PWSTR::null();
    }
    // SAFETY: `ptr` is a fresh, non-null allocation of `wide.len()` `u16`s that
    // cannot overlap `wide`.
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
    }
    PWSTR(ptr)
}

/// Reads a `CoTaskMemAlloc`-owned `PWSTR` the shell handed us (e.g. from
/// `ICredentialProviderUser::GetSid`), and frees it.
pub(crate) fn take_pwstr(s: PWSTR) -> String {
    if s.is_null() {
        return String::new();
    }
    // SAFETY: non-null, and the shell hands over a NUL-terminated string.
    let value = unsafe { s.to_string().unwrap_or_default() };
    // SAFETY: the string is `CoTaskMemAlloc`-owned and ours to free; it is not
    // read again after this.
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(
            s.0.cast_const().cast::<std::ffi::c_void>(),
        ));
    }
    value
}
