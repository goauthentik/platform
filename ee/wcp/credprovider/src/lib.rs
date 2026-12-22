#![expect(unsafe_code, reason = "COM DLL exports and Win32 FFI glue")]

use std::{
    ffi::c_void,
    mem, ptr,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, E_INVALIDARG, E_POINTER, ERROR_INSTALL_FAILURE,
            ERROR_SUCCESS, HMODULE, S_FALSE, S_OK,
        },
        System::{
            Com::IClassFactory,
            LibraryLoader::{
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
                GetModuleHandleExW,
            },
        },
    },
    core::{GUID, HRESULT, Interface as _, PCWSTR},
};

mod accounts;
mod credential;
mod factory;
mod helpers;
mod ipc;
mod provider;
mod strings;
mod syscalls;
mod sysd;
mod tile;

use factory::CredentialProviderFactory;

static FACTORY_LOCK_COUNT: AtomicUsize = AtomicUsize::new(0);
static DLL_MODULE: OnceLock<usize> = OnceLock::new();
static DLL_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

pub use ak_ee_wcp_wire::CLSID_CREDENTIAL_PROVIDER;

/// This DLL's own module handle: the tile bitmap is embedded here, not in the
/// host process's `.exe`.
pub(crate) fn own_module() -> HMODULE {
    HMODULE(ptr::with_exposed_provenance_mut(
        *DLL_MODULE.get_or_init(|| resolve_own_module().0.expose_provenance()),
    ))
}

/// Directory this DLL was loaded from — `ak_browser.exe` lives next to it.
pub(crate) fn dll_dir() -> &'static std::path::Path {
    DLL_DIR.get_or_init(|| {
        module_file_name(own_module())
            .parent()
            .map_or_default(std::path::Path::to_path_buf)
    })
}

fn resolve_own_module() -> HMODULE {
    let mut module = HMODULE::default();
    // SAFETY: with `FROM_ADDRESS` the name is only used as an address inside
    // this DLL (one of its statics), never read as a string; `module` is a valid
    // out-parameter, and `UNCHANGED_REFCOUNT` leaves nothing to release.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR((&raw const DLL_MODULE).cast::<u16>()),
            &raw mut module,
        )
    };
    if found.is_err() {
        return HMODULE::default();
    }
    module
}

fn module_file_name(module: HMODULE) -> std::path::PathBuf {
    let mut buf = [0_u16; 1024];
    // SAFETY: `buf` is a writable buffer whose length the binding passes along.
    let len = unsafe { GetModuleFileNameW(Some(module), &mut buf) };
    let name = usize::try_from(len)
        .ok()
        .and_then(|len| buf.get(..len))
        .unwrap_or_default();
    if name.is_empty() {
        return std::path::PathBuf::new();
    }
    std::path::PathBuf::from(String::from_utf16_lossy(name))
}

fn init_logging() {
    static LOG_INIT: std::sync::Once = std::sync::Once::new();
    LOG_INIT.call_once(|| {
        ak_platform::log::LogBuilder::new(ak_platform::string::PlatformString::new_with_default(
            "authentik Credential Provider",
        ))
        .with_default_filters()
        .allow_platform(true)
        // LogonUI has no console, so a shipped provider logs only to the
        // platform log. Debug builds — what `e2e` runs — also log to stdout,
        // the only way a failure inside the DLL shows up in captured output.
        .allow_stdout(cfg!(debug_assertions))
        .enable();
    });
}

/// Deferred MSI custom action that secures the `ak-wcp-browser` account.
///
/// Run as SYSTEM by `vpkg/windows/Package.wxs` right after the installer creates the
/// account with the password from the source: rotates it and denies the account
/// interactive/network logon at install time instead of at the first web sign-in.
/// Takes the `MSIHANDLE`, returns a Win32 code.
#[unsafe(no_mangle)]
pub extern "system" fn SecureServiceAccount(_install: u32) -> u32 {
    init_logging();
    let result = syscalls::reset_service_account_password().and_then(|(sid, _)| {
        syscalls::deny_interactive_and_network_logon(&sid).map_err(|e| eyre::eyre!("{e}"))
    });
    match result {
        Ok(()) => ERROR_SUCCESS.0,
        Err(e) => {
            log::error!("could not secure the service account: {e}");
            ERROR_INSTALL_FAILURE.0
        }
    }
}

/// `LogonUI` locates this provider via the registry entries the MSI installer
/// writes (`InprocServer32` etc.) — the DLL itself does not self-register.
#[unsafe(no_mangle)]
extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM hands us a writable out-pointer, checked non-null above.
    unsafe {
        *ppv = ptr::null_mut();
    }
    if rclsid.is_null() || riid.is_null() {
        return E_INVALIDARG;
    }

    init_logging();

    // SAFETY: non-null, and COM passes a GUID valid for this call.
    let rclsid = unsafe { *rclsid };
    // SAFETY: as above.
    let riid = unsafe { *riid };
    if rclsid != CLSID_CREDENTIAL_PROVIDER || riid != IClassFactory::IID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    let factory: IClassFactory = CredentialProviderFactory.into();
    // SAFETY: `ppv` is non-null and writable; the transmute hands the caller the
    // interface pointer along with the reference `factory` owned.
    unsafe {
        *ppv = mem::transmute::<IClassFactory, *mut c_void>(factory);
    }
    S_OK
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if FACTORY_LOCK_COUNT.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}
