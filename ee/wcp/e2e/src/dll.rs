//! Drives the real `ak_cred_provider.dll` via `LoadLibraryW`/
//! `DllGetClassObject`. No registry entry needed: `CPUS_CREDUI` plus the
//! `debug` capability works on an ordinary interactive desktop.
#![expect(unsafe_code, reason = "drives a COM DLL through raw Win32 FFI")]

use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt as _,
    path::{Path, PathBuf},
};

pub use ak_ee_wcp_wire::CLSID_CREDENTIAL_PROVIDER;
use windows::{
    Win32::{
        Foundation::{E_FAIL, FreeLibrary, HMODULE},
        System::{
            Com::{CoTaskMemFree, IClassFactory},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
        },
        UI::Shell::{
            CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
            CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE, CREDENTIAL_PROVIDER_STATUS_ICON,
            ICredentialProvider, ICredentialProviderCredential,
        },
    },
    core::{GUID, HRESULT, Interface as _, PCWSTR, PWSTR, s},
};

type DllGetClassObjectFn =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// Cargo puts every workspace member's output in one profile directory.
///
/// Test binaries live below it in `deps/<exe>` (old build-dir layout) or
/// `build/<pkg>/<hash>/out/<exe>` (layout since Rust 1.100), so the profile
/// directory is the parent of the nearest `deps` or `build` ancestor.
pub fn build_output_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.ancestors()
                .find(|d| d.file_name().is_some_and(|n| n == "deps" || n == "build"))
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
        .unwrap_or_default()
}

pub struct LoadedProvider {
    module: HMODULE,
    /// `Option` so `Drop` can release it *before* `FreeLibrary`: every COM
    /// pointer here is backed by vtable code inside the DLL, and releasing one
    /// after the module is unmapped jumps into freed pages.
    provider: Option<ICredentialProvider>,
}

impl LoadedProvider {
    pub fn load(dll_path: &Path) -> windows::core::Result<Self> {
        let wide: Vec<u16> = dll_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call.
        let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }?;

        // SAFETY: `module` was just loaded and is still mapped; `s!` yields a
        // NUL-terminated static ANSI string.
        let proc = unsafe { GetProcAddress(module, s!("DllGetClassObject")) }
            .ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        // SAFETY: `DllGetClassObject` is a COM-mandated export whose signature is
        // exactly `DllGetClassObjectFn`.
        let get_class_object: DllGetClassObjectFn = unsafe { std::mem::transmute(proc) };

        let mut factory_obj: *mut c_void = std::ptr::null_mut();
        // SAFETY: both GUIDs are statics/consts that outlive the call and
        // `factory_obj` is a valid out-pointer on this stack frame.
        unsafe {
            get_class_object(
                &CLSID_CREDENTIAL_PROVIDER,
                &IClassFactory::IID,
                &raw mut factory_obj,
            )
        }
        .ok()?;
        // SAFETY: `DllGetClassObject` succeeded, so `factory_obj` is an owned,
        // non-null `IClassFactory` reference that we now take ownership of.
        let factory: IClassFactory = unsafe { IClassFactory::from_raw(factory_obj) };

        // SAFETY: `factory` is a live class factory from the still-loaded DLL.
        let provider: ICredentialProvider = unsafe { factory.CreateInstance(None) }?;

        Ok(Self {
            module,
            provider: Some(provider),
        })
    }

    /// The provider instance. Borrowed rather than exposed as a field so it
    /// cannot outlive the `LoadedProvider` that keeps the DLL mapped.
    pub fn provider(&self) -> &ICredentialProvider {
        #[expect(clippy::expect_used, reason = "only `Drop` takes the provider")]
        self.provider
            .as_ref()
            .expect("provider is only taken in Drop")
    }
}

impl Drop for LoadedProvider {
    fn drop(&mut self) {
        // `Drop::drop` runs before fields are dropped, so leaving this to the
        // field drop would release the interface after `FreeLibrary` below.
        drop(self.provider.take());
        // SAFETY: `module` came from `LoadLibraryW` and every COM pointer into it
        // was released above.
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Shared by every test that drives a `Connect()`ed credential to completion,
/// however the provider was activated.
///
/// # Safety
/// `credential` must be a live `ICredentialProviderCredential` whose
/// `Connect()` has already run (or that has no outcome recorded — a valid
/// call in production, always answered with `CPGSR_NO_CREDENTIAL_FINISHED`).
pub unsafe fn get_serialization(
    credential: &ICredentialProviderCredential,
) -> (
    CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE,
    CREDENTIAL_PROVIDER_STATUS_ICON,
    CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
    String,
) {
    let mut response = CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE::default();
    let mut serialization = CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION::default();
    let mut status_text = PWSTR::null();
    let mut status_icon = CREDENTIAL_PROVIDER_STATUS_ICON::default();

    // SAFETY: the caller guarantees `credential` is live; every out-pointer is a
    // local that outlives the call.
    unsafe {
        #[expect(
            clippy::expect_used,
            reason = "test helper, a failure should panic the test"
        )]
        credential
            .GetSerialization(
                &raw mut response,
                &raw mut serialization,
                &raw mut status_text,
                &raw mut status_icon,
            )
            .expect("GetSerialization");
    }

    let text = if status_text.is_null() {
        String::new()
    } else {
        // SAFETY: non-null, and `GetSerialization` returns a NUL-terminated
        // string.
        let s = unsafe { status_text.to_string() }.unwrap_or_default();
        // SAFETY: `GetSerialization` allocated `status_text` with `CoTaskMemAlloc`
        // and hands ownership to the caller; it is not used afterwards.
        unsafe {
            CoTaskMemFree(Some(status_text.0.cast::<c_void>().cast_const()));
        }
        s
    };

    (response, status_icon, serialization, text)
}
