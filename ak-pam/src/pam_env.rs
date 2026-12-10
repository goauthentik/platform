//! Bindings for the libpam environment functions `pam-bindings` doesn't expose.
#![expect(unsafe_code, reason = "libpam FFI glue")]

use std::ffi::{CStr, CString, c_void};

use libc::{c_char, free};
use pam::{constants::PamResultCode, module::PamHandle};

use crate::PamError;

#[link(name = "pam")]
unsafe extern "C" {
    /// Retrieve a single env var (returns a malloc’d C string owned by PAM)
    fn pam_getenv(pamh: *const PamHandle, name: *const c_char) -> *mut c_char;

    /// Add or update an env var in PAM (expects "KEY=VAL" malloc’d internally)
    fn pam_putenv(pamh: *const PamHandle, name_value: *const c_char) -> PamResultCode;

    /// Get a list of all PAM environment variables
    fn pam_getenvlist(pamh: *const PamHandle) -> *mut *mut c_char;
}

pub(crate) fn pam_get_env(pamh: &mut PamHandle, key: &str) -> Option<String> {
    let c_key = CString::new(key).ok()?;
    // SAFETY: `pamh` is the live handle PAM passed to this module and `c_key` is a valid
    // NUL-terminated string that outlives the call; the returned pointer, when non-null, points
    // to a NUL-terminated string owned by libpam that stays valid while we copy it.
    unsafe {
        let ptr = pam_getenv(pamh, c_key.as_ptr());
        if ptr.is_null() {
            None
        } else {
            // pointer owned by libpam; don’t free
            Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
        }
    }
}

pub(crate) fn pam_put_env(pamh: &mut PamHandle, key: &str, val: &str) -> Result<(), PamError> {
    let kv = format!("{key}={val}");
    let c_kv = CString::new(kv).map_err(|_| PamError::from(PamResultCode::PAM_INCOMPLETE))?;
    // SAFETY: `pamh` is the live PAM handle and `c_kv` is NUL-terminated; libpam copies it.
    let ret = unsafe { pam_putenv(pamh, c_kv.as_ptr()) };
    if ret == PamResultCode::PAM_SUCCESS {
        Ok(())
    } else {
        Err(ret.into())
    }
}

pub(crate) fn pam_list_env(pamh: &mut PamHandle) -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: `pamh` is the live PAM handle. pam_getenvlist returns a NULL-terminated array of
    // malloc'd NUL-terminated strings that the caller owns, so each entry and the array itself
    // are read until the NULL sentinel and then freed exactly once.
    unsafe {
        let list = pam_getenvlist(pamh);
        if list.is_null() {
            return out;
        }
        let mut idx = 0;
        loop {
            let ptr = *list.add(idx);
            if ptr.is_null() {
                break;
            }
            out.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
            free(ptr.cast::<c_void>());
            idx += 1;
        }
        free(list.cast::<c_void>());
    }
    out
}
