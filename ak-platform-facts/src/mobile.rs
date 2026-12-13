//! Device details iOS and Android only expose through platform APIs, not osquery or sysinfo.

/// The device model identifier, e.g. `iPhone15,4` (sysinfo's `hw.model` is the board, `D83AP`).
#[cfg(target_os = "ios")]
#[expect(unsafe_code, reason = "sysctlbyname FFI")]
pub(crate) fn model() -> Option<String> {
    let mut buf = [0_u8; 64];
    let mut len = buf.len();
    // SAFETY: `buf` is writable for `len` bytes and the name is NUL-terminated.
    let ret = unsafe {
        libc::sysctlbyname(
            c"hw.machine".as_ptr(),
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0_usize,
        )
    };
    if ret != 0_i32 {
        return None;
    }
    let s = std::ffi::CStr::from_bytes_until_nul(&buf)
        .ok()?
        .to_str()
        .ok()?;
    crate::query::non_empty(s.to_owned())
}

#[cfg(target_os = "ios")]
#[expect(clippy::unnecessary_wraps, reason = "signature shared with Android")]
pub(crate) fn manufacturer() -> Option<String> {
    Some("Apple".to_owned())
}

/// An Android system property, e.g. `ro.product.model`.
#[cfg(target_os = "android")]
#[expect(unsafe_code, reason = "__system_property_get FFI")]
pub(crate) fn property(name: &std::ffi::CStr) -> Option<String> {
    let mut buf = [0_u8; libc::PROP_VALUE_MAX as usize];
    // SAFETY: `buf` is PROP_VALUE_MAX bytes, the most the call writes, and `name` is
    // NUL-terminated.
    let len = unsafe { libc::__system_property_get(name.as_ptr(), buf.as_mut_ptr().cast()) };
    let len = usize::try_from(len).ok()?;
    let s = std::str::from_utf8(buf.get(..len)?).ok()?;
    crate::query::non_empty(s.to_owned())
}

#[cfg(target_os = "android")]
pub(crate) fn model() -> Option<String> {
    property(c"ro.product.model")
}

#[cfg(target_os = "android")]
pub(crate) fn manufacturer() -> Option<String> {
    property(c"ro.product.manufacturer")
}
