//! Narrow seams around the Windows calls with real side effects, so the logic
//! deciding *when* to call them can be tested against a fake.
#![expect(unsafe_code, reason = "Win32 FFI glue")]

use std::ffi::c_void;

use ak_platform_keyring::{KeyringError, windows::WindowsStore};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_LOGON_FAILURE, ERROR_NOT_ALL_ASSIGNED, ERROR_PASSWORD_EXPIRED,
            ERROR_PASSWORD_MUST_CHANGE, GENERIC_ALL, GetLastError, HANDLE, HLOCAL, HWND, LPARAM,
            LUID, LocalFree, RECT, WIN32_ERROR,
        },
        NetworkManagement::NetManagement::{NetUserChangePassword, NetUserSetInfo, USER_INFO_1003},
        Security::{
            ACL, AdjustTokenPrivileges,
            Authentication::Identity::{
                LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_STRING, LSA_UNICODE_STRING,
                LsaAddAccountRights, LsaClose, LsaConnectUntrusted, LsaDeregisterLogonProcess,
                LsaLookupAuthenticationPackage, LsaOpenPolicy, POLICY_CREATE_ACCOUNT,
            },
            Authorization::{
                ConvertSidToStringSidW, EXPLICIT_ACCESS_W, GetSecurityInfo, NO_MULTIPLE_TRUSTEE,
                SE_OBJECT_TYPE, SE_WINDOW_OBJECT, SET_ACCESS, SetEntriesInAclW, SetSecurityInfo,
                TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
            },
            CreateRestrictedToken, DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE,
            GetTokenInformation, LOGON32_LOGON_NETWORK, LOGON32_LOGON_SERVICE,
            LOGON32_PROVIDER_DEFAULT, LUID_AND_ATTRIBUTES, LogonUserW, LookupAccountNameW,
            LookupAccountSidW, LookupPrivilegeValueW, NO_INHERITANCE, PSECURITY_DESCRIPTOR, PSID,
            SE_PRIVILEGE_ENABLED, SID_NAME_USE, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
            TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{READ_CONTROL, WRITE_DAC},
        System::{
            StationsAndDesktops::{DESKTOP_CONTROL_FLAGS, GetProcessWindowStation, OpenDesktopW},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, GetForegroundWindow, GetSystemMetrics,
            GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
            SM_REMOTESESSION, SetForegroundWindow,
        },
    },
    core::{PCWSTR, PSTR, PWSTR, w},
};
use windows_core::BOOL;

pub(crate) trait AuthPackageLookup {
    fn negotiate_package(&self) -> windows::core::Result<u32>;
}

pub(crate) trait LocalAccountPassword {
    /// Administrative reset. Orphans the account's DPAPI master key — stored
    /// passwords, EFS files and certificates become unreadable — so this is for
    /// first use and for recovering an account whose password we lost.
    fn reset(&self, username: &str, password: &str) -> windows::core::Result<()>;

    /// Self-service change. Supplying the old password lets LSA re-encrypt the
    /// DPAPI master key instead of orphaning it, hence rotating through here.
    fn change(&self, username: &str, old: &str, new: &str) -> windows::core::Result<()>;

    /// Whether `password` is still this account's password. Only codes saying
    /// something definite about the credential produce an `Ok`: "could not
    /// tell" must not be read as "wrong password".
    fn validate(&self, username: &str, password: &str) -> windows::core::Result<PasswordCheck>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PasswordCheck {
    Valid,
    /// Correct, but the account will not accept it for logon until it changes.
    Expired,
    Rejected,
}

/// Where the local account's password is kept between sign-ins.
pub(crate) trait PasswordStore {
    fn load(&self, sid: &str) -> eyre::Result<Option<String>>;
    fn save(&self, sid: &str, password: &str) -> eyre::Result<()>;
}

/// Whether this provider is running in a remote (RDP) session.
///
/// `SM_REMOTESESSION` answers for the asking process's own session, which is
/// the right test here: the DLL is loaded into whichever `LogonUI` is showing
/// the tile. A machine can have someone at the console and someone over RDP at
/// once, and only one of those is ours.
pub(crate) fn is_remote_session() -> bool {
    // SAFETY: a plain query with no pointers involved.
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// The window-manager calls behind pushing `ak_browser.exe`'s window to the
/// front. Windows are a bare `isize` rather than an `HWND` so the policy driving
/// them can be tested without a desktop to enumerate.
pub(crate) trait ForegroundControl {
    fn foreground_pid(&self) -> Option<u32>;
    fn visible_top_level_window(&self, pid: u32) -> Option<isize>;
    fn allow_set_foreground(&self, pid: u32) -> bool;
    fn set_foreground(&self, window: isize) -> bool;
}

pub(crate) struct RealSyscalls;

/// The plain `u32` that `Net*` calls return (`NET_API_STATUS`), a Win32 error code.
pub(crate) trait NetApiStatus {
    fn ok(self) -> windows::core::Result<()>;
}

impl NetApiStatus for u32 {
    fn ok(self) -> windows::core::Result<()> {
        WIN32_ERROR(self).ok()
    }
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `LSA_STRING` is counted, but `MaximumLength` is expected to cover a trailing
/// NUL — what `LsaInitString` produces for a C literal — so `name` must end in
/// `\0` or the claimed `len + 1` overruns the buffer.
fn lsa_string(name: &'static [u8]) -> LSA_STRING {
    let len = u16::try_from(name.len()).unwrap_or(u16::MAX);
    LSA_STRING {
        Length: len.saturating_sub(1),
        MaximumLength: len,
        Buffer: PSTR(name.as_ptr().cast_mut()),
    }
}

impl ForegroundControl for RealSyscalls {
    fn foreground_pid(&self) -> Option<u32> {
        // SAFETY: a plain query with no pointers involved.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0_u32;
        // SAFETY: `pid` is a valid out-parameter; a stale `hwnd` only fails.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
        }
        (pid != 0).then_some(pid)
    }

    fn visible_top_level_window(&self, pid: u32) -> Option<isize> {
        let mut search = WindowSearch { pid, found: 0 };
        // `EnumWindows` walks the *calling thread's* desktop, so this only
        // works from one of LogonUI's own threads. It reports failure when the
        // callback stops the walk early — which is what a match does — so
        // `found` is the answer rather than the result.
        // SAFETY: `search` outlives the walk, and the callback is the only thing
        // that reads the `LPARAM` back as a `WindowSearch`.
        let _ = unsafe {
            EnumWindows(
                Some(find_window_of_process),
                LPARAM(
                    std::ptr::from_mut(&mut search)
                        .expose_provenance()
                        .cast_signed(),
                ),
            )
        };
        (search.found != 0).then_some(search.found)
    }

    fn allow_set_foreground(&self, pid: u32) -> bool {
        // SAFETY: a plain call with no pointers involved.
        match unsafe { AllowSetForegroundWindow(pid) } {
            Ok(()) => true,
            Err(e) => {
                log::debug!("AllowSetForegroundWindow({pid}) failed: {e}");
                false
            }
        }
    }

    fn set_foreground(&self, window: isize) -> bool {
        let hwnd = HWND(std::ptr::with_exposed_provenance_mut(
            window.cast_unsigned(),
        ));
        // SAFETY: a stale or foreign window handle only makes the call fail.
        unsafe { SetForegroundWindow(hwnd) }.as_bool()
    }
}

struct WindowSearch {
    pid: u32,
    found: isize,
}

/// Stops at the sign-in window, matched on its title rather than by being the
/// first visible one: `WebView2` puts up a `WS_EX_NOACTIVATE` tool window long
/// before the sign-in window is revealed, and `SetForegroundWindow` can never
/// activate that one, so nudging it spends the grant for nothing.
unsafe extern "system" fn find_window_of_process(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `visible_top_level_window` passes a pointer to a `WindowSearch`
    // that outlives the `EnumWindows` call driving this callback.
    let search = unsafe {
        &mut *std::ptr::with_exposed_provenance_mut::<WindowSearch>(lparam.0.cast_unsigned())
    };

    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid out-parameter; `hwnd` comes from `EnumWindows`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
    }
    // SAFETY: `hwnd` comes from `EnumWindows`.
    if pid != search.pid || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return true.into();
    }

    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid out-parameter; `hwnd` comes from `EnumWindows`.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_err()
        || rect.right <= rect.left
        || rect.bottom <= rect.top
    {
        return true.into();
    }

    let mut title = [0_u16; 128];
    // SAFETY: `title` is a writable buffer whose length the binding passes along.
    let len = unsafe { GetWindowTextW(hwnd, &mut title) };
    let title = usize::try_from(len)
        .ok()
        .and_then(|len| title.get(..len))
        .unwrap_or_default();
    if title.is_empty() || String::from_utf16_lossy(title) != ak_ee_wcp_wire::WINDOW_TITLE {
        return true.into();
    }

    search.found = hwnd.0.expose_provenance().cast_signed();
    false.into()
}

impl AuthPackageLookup for RealSyscalls {
    fn negotiate_package(&self) -> windows::core::Result<u32> {
        let mut lsa_handle = HANDLE::default();
        // SAFETY: `lsa_handle` is a valid out-parameter.
        unsafe { LsaConnectUntrusted(&raw mut lsa_handle) }.ok()?;

        let lsa_name = lsa_string(b"Negotiate\0");
        let mut auth_package = 0_u32;
        // SAFETY: `lsa_handle` was just connected; `lsa_name` points into a
        // static NUL-terminated literal and `auth_package` is a valid out-parameter.
        let status = unsafe {
            LsaLookupAuthenticationPackage(lsa_handle, &raw const lsa_name, &raw mut auth_package)
        };
        // SAFETY: `lsa_handle` is ours and not used after this.
        unsafe {
            let _ = LsaDeregisterLogonProcess(lsa_handle);
        }

        // `NTSTATUS::ok()` is only a sign test, so an informational status
        // would pass while leaving `auth_package` at 0 — a package id LSA never
        // wrote. Only STATUS_SUCCESS means the out-param is meaningful.
        if status.0 != 0_i32 {
            return Err(status.to_hresult().into());
        }
        log::debug!("LSA resolved the Negotiate authentication package to {auth_package}");
        Ok(auth_package)
    }
}

impl LocalAccountPassword for RealSyscalls {
    fn reset(&self, username: &str, password: &str) -> windows::core::Result<()> {
        let username_wide = wide(username);
        let password_wide = wide(password);

        let info = USER_INFO_1003 {
            usri1003_password: PWSTR(password_wide.as_ptr().cast_mut()),
        };

        // SAFETY: both strings are NUL-terminated and, like `info`, outlive the
        // call; level 1003 matches `info`'s type, and the password is only read.
        unsafe {
            NetUserSetInfo(
                PCWSTR::null(),
                PCWSTR(username_wide.as_ptr()),
                1003,
                (&raw const info).cast::<u8>(),
                None,
            )
        }
        .ok()
    }

    fn change(&self, username: &str, old: &str, new: &str) -> windows::core::Result<()> {
        let username_wide = wide(username);
        let old_wide = wide(old);
        let new_wide = wide(new);

        // SAFETY: all three strings are NUL-terminated and outlive the call.
        unsafe {
            NetUserChangePassword(
                PCWSTR::null(),
                PCWSTR(username_wide.as_ptr()),
                PCWSTR(old_wide.as_ptr()),
                PCWSTR(new_wide.as_ptr()),
            )
        }
        .ok()
    }

    fn validate(&self, username: &str, password: &str) -> windows::core::Result<PasswordCheck> {
        let username_wide = wide(username);
        let password_wide = wide(password);

        // A network logon validates the credential without building a session;
        // `.` scopes the lookup to this machine's account database.
        let mut token = HANDLE::default();
        // SAFETY: both strings are NUL-terminated and outlive the call, and
        // `token` is a valid out-parameter.
        let result = unsafe {
            LogonUserW(
                PCWSTR(username_wide.as_ptr()),
                w!("."),
                PCWSTR(password_wide.as_ptr()),
                LOGON32_LOGON_NETWORK,
                LOGON32_PROVIDER_DEFAULT,
                &raw mut token,
            )
        };

        match result {
            Ok(()) => {
                // SAFETY: the logon succeeded, so `token` is ours to close.
                unsafe {
                    let _ = CloseHandle(token);
                }
                Ok(PasswordCheck::Valid)
            }
            // Anything else — a policy denying network logons, a locked-out or
            // disabled account — is inconclusive rather than wrong, and the
            // caller must not reset on the strength of it.
            Err(e) if e.code() == ERROR_LOGON_FAILURE.to_hresult() => Ok(PasswordCheck::Rejected),
            Err(e)
                if e.code() == ERROR_PASSWORD_EXPIRED.to_hresult()
                    || e.code() == ERROR_PASSWORD_MUST_CHANGE.to_hresult() =>
            {
                Ok(PasswordCheck::Expired)
            }
            Err(e) => Err(e),
        }
    }
}

/// Keyring-backed [`PasswordStore`], keyed by SID so renaming the account does
/// not orphan the entry.
///
/// [`WindowsStore`] directly rather than `ak_platform_keyring::store()`, which
/// resolves to the in-memory store under `debug_assertions` and would lose the
/// password between `LogonUI` processes in every development build.
pub(crate) struct KeyringPasswordStore {
    store: WindowsStore,
    service: String,
}

impl Default for KeyringPasswordStore {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyringPasswordStore {
    pub(crate) fn new() -> Self {
        Self {
            store: WindowsStore::new_local_machine(),
            service: ak_platform_keyring::service("wcp-account-password"),
        }
    }
}

impl PasswordStore for KeyringPasswordStore {
    fn load(&self, sid: &str) -> eyre::Result<Option<String>> {
        match self.store.get_blocking(&self.service, sid) {
            Ok(password) => Ok(Some(password)),
            Err(KeyringError::NotFound()) => Ok(None),
            Err(e) => Err(eyre::eyre!("{e}")),
        }
    }

    fn save(&self, sid: &str, password: &str) -> eyre::Result<()> {
        self.store
            .set_blocking(&self.service, sid, password)
            .map_err(|e| eyre::eyre!("{e}"))
    }
}

/// The dedicated local account `ak_browser.exe` runs as instead of SYSTEM.
/// Created by the installer (`vpkg/windows/Package.wxs`'s `util:User`) — keep
/// this in step with that element's `Name` attribute.
pub(crate) const SERVICE_ACCOUNT_NAME: &str = "ak-wcp-browser";

/// Resolves the service account's name to a SID: a name is all the installer
/// leaves behind, and both `LsaAddAccountRights` and the desktop ACL grant
/// below want one.
pub(crate) fn account_sid(username: &str) -> windows::core::Result<Vec<u8>> {
    let username_wide = wide(username);
    // Comfortably over the practical maximum for a SID (well under 68 bytes)
    // and for any domain name `LookupAccountNameW` might report.
    let mut sid = vec![0_u8; 256];
    let mut sid_len = buffer_len(&sid);
    let mut domain = [0_u16; 256];
    let mut domain_len = buffer_len(&domain);
    let mut use_ = SID_NAME_USE::default();
    // SAFETY: `username_wide` is NUL-terminated, each buffer is passed with its
    // own length, and the remaining arguments are valid out-parameters.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(username_wide.as_ptr()),
            Some(PSID(sid.as_mut_ptr().cast::<c_void>())),
            &raw mut sid_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut domain_len,
            &raw mut use_,
        )?;
    }
    sid.truncate(usize::try_from(sid_len).unwrap_or(usize::MAX));
    Ok(sid)
}

/// A buffer's length in elements, as the `u32` Win32 takes it.
fn buffer_len<T>(buf: &[T]) -> u32 {
    u32::try_from(buf.len()).unwrap_or(u32::MAX)
}

/// The first `len` elements a Win32 call reported writing into `buf`.
fn written<T>(buf: &[T], len: u32) -> &[T] {
    usize::try_from(len)
        .ok()
        .and_then(|len| buf.get(..len))
        .unwrap_or(buf)
}

fn lsa_unicode_string(wide: &[u16]) -> LSA_UNICODE_STRING {
    let bytes = u16::try_from(wide.len() * 2).unwrap_or(u16::MAX);
    LSA_UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: PWSTR(wide.as_ptr().cast_mut()),
    }
}

/// Best-effort "who are we actually running as", for the log line before a
/// privilege-enable failure. Policy denying the privilege and the token not
/// being the SYSTEM token this design assumes need different fixes, and
/// nothing else in that log line tells them apart.
fn current_token_identity() -> String {
    // SAFETY: every out-parameter below is a local that outlives its call, buffer
    // lengths are passed alongside their buffers, the SID read from `buf` is only
    // used while `buf` is alive, and `token` is closed exactly once.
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
            buffer_len(&buf),
            &raw mut ret_len,
        );

        let identity = if got_user.is_ok() {
            let sid = buf.as_ptr().cast::<TOKEN_USER>().read_unaligned().User.Sid;
            let mut name = [0_u16; 256];
            let mut name_len = buffer_len(&name);
            let mut domain = [0_u16; 256];
            let mut domain_len = buffer_len(&domain);
            let mut use_ = SID_NAME_USE::default();
            if LookupAccountSidW(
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
                    String::from_utf16_lossy(written(&domain, domain_len)),
                    String::from_utf16_lossy(written(&name, name_len))
                )
            } else {
                "<could not resolve the token's account name>".to_owned()
            }
        } else {
            "<could not read the token's user>".to_owned()
        };

        let _ = CloseHandle(token);
        identity
    }
}

/// SYSTEM's token holds every privilege this file needs, but — like any not
/// `SE_PRIVILEGE_ENABLED_BY_DEFAULT` — disabled until asked for, and the APIs
/// needing one check it as active rather than merely present. `display` is for
/// the failure log line, which `AdjustTokenPrivileges` cannot fill in itself.
pub(crate) fn enable_privilege(name: PCWSTR, display: &str) -> windows::core::Result<()> {
    // SAFETY: `name` is a NUL-terminated privilege name, `token` and `luid` are
    // valid out-parameters, `privileges` outlives the adjust call, and `token`
    // is closed exactly once.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &raw mut token)?;

        let mut luid = LUID::default();
        let result = (|| {
            LookupPrivilegeValueW(PCWSTR::null(), name, &raw mut luid)?;
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            AdjustTokenPrivileges(token, false, Some(&raw const privileges), 0, None, None)?;
            // The call above reports success even when the privilege was not
            // held to enable in the first place.
            if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
                log::error!(
                    "{display} is not held by this token at all (running as {})",
                    current_token_identity()
                );
                return ERROR_NOT_ALL_ASSIGNED.ok();
            }
            Ok(())
        })();

        let _ = CloseHandle(token);
        result
    }
}

/// Mints a primary token for the service account by logging it on with its
/// stored password, then strips every privilege from the result — as GCPW does
/// for its own `LogonUI`-hosted sign-in UI (`CreateLogonToken` in
/// `chrome/credential_provider/gaiacp/gcp_utils.cc`). `LOGON32_LOGON_SERVICE`
/// rather than `_BATCH`, whose token cannot create named synchronization
/// objects (`BROWSER_PRIVILEGE.md`).
pub(crate) fn service_account_token(
    username: &str,
    password: &str,
) -> windows::core::Result<HANDLE> {
    let username_wide = wide(username);
    let password_wide = wide(password);

    let mut primary = HANDLE::default();
    // SAFETY: both strings are NUL-terminated and outlive the call, and
    // `primary` is a valid out-parameter.
    unsafe {
        LogonUserW(
            PCWSTR(username_wide.as_ptr()),
            w!("."),
            PCWSTR(password_wide.as_ptr()),
            LOGON32_LOGON_SERVICE,
            LOGON32_PROVIDER_DEFAULT,
            &raw mut primary,
        )?;
    }

    let mut restricted = HANDLE::default();
    // SAFETY: `primary` is the token just minted and `restricted` a valid
    // out-parameter.
    let result = unsafe {
        CreateRestrictedToken(
            primary,
            DISABLE_MAX_PRIVILEGE,
            None,
            None,
            None,
            &raw mut restricted,
        )
    };
    // SAFETY: `primary` is ours and not used after this.
    unsafe {
        let _ = CloseHandle(primary);
    }
    result?;
    Ok(restricted)
}

/// String form of a SID, for the keyring's `sid` key. `account_sid` returns raw
/// bytes for the Win32 calls that want a `PSID`, but the keyring store (like the
/// interactive user's, `credential.rs`) is keyed by the string form.
pub(crate) fn sid_to_string(sid: &[u8]) -> windows::core::Result<String> {
    // SAFETY: `sid` holds a SID from `LookupAccountNameW`.
    unsafe { psid_to_string(PSID(sid.as_ptr().cast_mut().cast::<c_void>())) }
}

/// # Safety
///
/// `sid` must point at a valid SID.
pub(crate) unsafe fn psid_to_string(sid: PSID) -> windows::core::Result<String> {
    // SAFETY: `sid` is valid per the caller's contract and only read; `wide_sid`
    // is read only after the conversion succeeded, and freed with `LocalFree`
    // exactly once as the API requires.
    unsafe {
        let mut wide_sid = PWSTR(std::ptr::null_mut());
        ConvertSidToStringSidW(sid, &raw mut wide_sid)?;
        let result = String::from_utf16_lossy(wide_sid.as_wide());
        let _ = LocalFree(Some(HLOCAL(wide_sid.0.cast::<c_void>())));
        Ok(result)
    }
}

/// Adds `sid` to `handle`'s DACL with `access_mask`, preserving every existing
/// entry: `SetEntriesInAclW` merges onto `old_dacl`, where replacing outright
/// would drop the SYSTEM/Administrators access this process itself needs.
unsafe fn grant_access(
    handle: HANDLE,
    object_type: SE_OBJECT_TYPE,
    sid: &[u8],
    access_mask: u32,
) -> windows::core::Result<()> {
    // SAFETY: `handle` is valid per the caller's contract; every out-parameter
    // is a local that outlives its call, `sid` outlives the ACL built from it,
    // and both `LocalAlloc`ed results are freed exactly once.
    unsafe {
        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        GetSecurityInfo(
            handle,
            object_type,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&raw mut old_dacl),
            None,
            Some(&raw mut sd),
        )
        .ok()?;

        let trustee = TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            // With `TRUSTEE_IS_SID` this carries the SID itself, never read as text.
            ptstrName: PWSTR(sid.as_ptr().cast_mut().cast::<c_void>().cast::<u16>()),
        };
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access_mask,
            grfAccessMode: SET_ACCESS,
            grfInheritance: NO_INHERITANCE,
            Trustee: trustee,
        };

        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        let entries_result = SetEntriesInAclW(Some(&[entry]), Some(old_dacl), &raw mut new_dacl);
        let set_result = if entries_result.is_ok() {
            SetSecurityInfo(
                handle,
                object_type,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(new_dacl),
                None,
            )
        } else {
            entries_result
        };

        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if !new_dacl.is_null() {
            let _ = LocalFree(Some(HLOCAL(new_dacl.cast::<c_void>())));
        }

        set_result.ok()
    }
}

/// Grants the service account's SID access to the secure desktop, which a
/// non-SYSTEM token has none of by default — see `BROWSER_PRIVILEGE.md` for the
/// tradeoff. Idempotent, and only correct from inside `LogonUI`'s own process:
/// `GetProcessWindowStation`/`OpenDesktopW` resolve relative to the *caller's*
/// window station, `WinSta0` here.
pub(crate) fn ensure_desktop_access(sid: &[u8]) -> windows::core::Result<()> {
    // SAFETY: both handles come straight from the calls opening them, and the
    // desktop name is a static NUL-terminated string.
    unsafe {
        let winsta = GetProcessWindowStation()?;
        grant_access(HANDLE(winsta.0), SE_WINDOW_OBJECT, sid, GENERIC_ALL.0)?;

        let desktop = OpenDesktopW(
            w!("Winlogon"),
            DESKTOP_CONTROL_FLAGS(0),
            false,
            (READ_CONTROL | WRITE_DAC).0,
        )?;
        grant_access(HANDLE(desktop.0), SE_WINDOW_OBJECT, sid, GENERIC_ALL.0)
    }
}

/// Grants the service account's SID rights to create objects in this session's
/// `BaseNamedObjects`, the Object Manager directory Windows resolves
/// `Local\`-prefixed names into. The native `NtOpenDirectoryObject` because no
/// Win32 wrapper opens an arbitrary Object Manager directory the way
/// `OpenDesktopW` does for desktops. Mirrors GCPW's
/// `AllowLogonSIDOnLocalBasedNamedObjects`
/// (`chrome/credential_provider/gaiacp/os_process_manager.cc`), including its
/// narrower-than-`GENERIC_ALL` mask — see `BROWSER_PRIVILEGE.md`.
pub(crate) fn ensure_base_named_objects_access(sid: &[u8]) -> windows::core::Result<()> {
    use windows::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::NtOpenDirectoryObject,
            System::SystemServices::{
                DIRECTORY_CREATE_OBJECT, DIRECTORY_CREATE_SUBDIRECTORY, DIRECTORY_QUERY,
                DIRECTORY_TRAVERSE,
            },
        },
        Win32::{
            Foundation::UNICODE_STRING,
            System::{RemoteDesktop::ProcessIdToSessionId, Threading::GetCurrentProcessId},
        },
    };

    let mut session_id = 0_u32;
    // SAFETY: `session_id` is a valid out-parameter.
    unsafe {
        ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session_id)?;
    }

    let path = if session_id == 0 {
        r"\BaseNamedObjects".to_owned()
    } else {
        format!(r"\Sessions\{session_id}\BaseNamedObjects")
    };
    let path_wide = wide(&path);
    let max_len = u16::try_from(path_wide.len() * 2).unwrap_or(u16::MAX);
    let name = UNICODE_STRING {
        Length: max_len.saturating_sub(2),
        MaximumLength: max_len,
        Buffer: PWSTR(path_wide.as_ptr().cast_mut()),
    };
    let object_attributes = OBJECT_ATTRIBUTES {
        Length: u32::try_from(size_of::<OBJECT_ATTRIBUTES>()).unwrap_or(u32::MAX),
        ObjectName: &raw const name,
        ..Default::default()
    };

    // SAFETY: `object_attributes` and the `name`/`path_wide` it points at
    // outlive the open, `directory` is a valid out-parameter, and the opened
    // handle is closed exactly once.
    unsafe {
        let mut directory = HANDLE::default();
        NtOpenDirectoryObject(
            &raw mut directory,
            DIRECTORY_TRAVERSE | READ_CONTROL.0 | WRITE_DAC.0,
            &raw const object_attributes,
        )
        .ok()?;

        let result = grant_access(
            directory,
            SE_WINDOW_OBJECT,
            sid,
            DIRECTORY_QUERY
                | DIRECTORY_TRAVERSE
                | DIRECTORY_CREATE_OBJECT
                | DIRECTORY_CREATE_SUBDIRECTORY,
        );
        let _ = CloseHandle(directory);
        result
    }
}

/// Denies the service account the logon types that would let it sign someone
/// in: it must not be usable at the very screen it serves. `Service`, what
/// `service_account_token` uses, is deliberately not among them.
/// `LsaAddAccountRights` is idempotent, so this is safe on every load.
pub(crate) fn deny_interactive_and_network_logon(sid: &[u8]) -> windows::core::Result<()> {
    const RIGHTS: [&str; 3] = [
        "SeDenyInteractiveLogonRight",
        "SeDenyNetworkLogonRight",
        "SeDenyRemoteInteractiveLogonRight",
    ];
    let wide_rights: Vec<Vec<u16>> = RIGHTS.iter().map(|r| r.encode_utf16().collect()).collect();
    let lsa_rights: Vec<LSA_UNICODE_STRING> =
        wide_rights.iter().map(|w| lsa_unicode_string(w)).collect();

    // SAFETY: `object_attrs` and `policy_handle` outlive the open, `sid` and
    // the strings `lsa_rights` points into outlive the add, and the policy
    // handle is closed exactly once.
    unsafe {
        let mut policy_handle = LSA_HANDLE::default();
        let object_attrs = LSA_OBJECT_ATTRIBUTES::default();
        LsaOpenPolicy(
            None,
            &raw const object_attrs,
            POLICY_CREATE_ACCOUNT.cast_unsigned(),
            &raw mut policy_handle,
        )
        .ok()?;

        let status = LsaAddAccountRights(
            policy_handle,
            PSID(sid.as_ptr().cast_mut().cast::<c_void>()),
            &lsa_rights,
        );
        let _ = LsaClose(policy_handle);
        status.ok()
    }
}

/// The service account's password: established once and reused after that, same
/// state machine as the interactive user's own account
/// (`credential.rs::account_password`, `LOCAL_PASSWORD.md`), where an
/// administrative reset orphans the DPAPI master key. That reasoning does not
/// apply to an account nothing signs into interactively, but reuse costs
/// nothing and churning the account on every logon buys nothing.
/// Returns the raw SID alongside the password: the caller needs the same SID
/// right after this for the hardening ACL grants, and resolving it here too
/// would be a second `LookupAccountNameW` for an answer already in hand.
pub(crate) fn service_account_password() -> eyre::Result<(Vec<u8>, String)> {
    let sid = account_sid(SERVICE_ACCOUNT_NAME).map_err(|e| eyre::eyre!("{e}"))?;
    let sid_str = sid_to_string(&sid).map_err(|e| eyre::eyre!("{e}"))?;
    let store = KeyringPasswordStore::new();

    if let Some(stored) = store.load(&sid_str)? {
        match RealSyscalls.validate(SERVICE_ACCOUNT_NAME, &stored) {
            Ok(PasswordCheck::Valid) => return Ok((sid, stored)),
            Ok(PasswordCheck::Expired) => {
                let new =
                    crate::helpers::generate_random_password().map_err(|e| eyre::eyre!("{e}"))?;
                if RealSyscalls
                    .change(SERVICE_ACCOUNT_NAME, &stored, &new)
                    .is_ok()
                {
                    let _ = store.save(&sid_str, &new);
                    return Ok((sid, new));
                }
            }
            // Changed out of band.
            Ok(PasswordCheck::Rejected) => {}
            // Inconclusive, not wrong — see credential.rs::stored_password.
            Err(e) => {
                log::warn!(
                    "could not verify the service account's stored password ({e}); using it anyway"
                );
                return Ok((sid, stored));
            }
        }
    }

    reset_and_store(sid, &sid_str, &store)
}

/// Replaces the service account's password unconditionally. The installer creates
/// the account with a password that's in the source, so the MSI calls this right
/// after; checking the stored one first can't be trusted there, as `validate`'s
/// network logon is inconclusive once the account is denied network logon.
pub(crate) fn reset_service_account_password() -> eyre::Result<(Vec<u8>, String)> {
    let sid = account_sid(SERVICE_ACCOUNT_NAME).map_err(|e| eyre::eyre!("{e}"))?;
    let sid_str = sid_to_string(&sid).map_err(|e| eyre::eyre!("{e}"))?;
    reset_and_store(sid, &sid_str, &KeyringPasswordStore::new())
}

fn reset_and_store(
    sid: Vec<u8>,
    sid_str: &str,
    store: &KeyringPasswordStore,
) -> eyre::Result<(Vec<u8>, String)> {
    let password = crate::helpers::generate_random_password().map_err(|e| eyre::eyre!("{e}"))?;
    RealSyscalls
        .reset(SERVICE_ACCOUNT_NAME, &password)
        .map_err(|e| eyre::eyre!("{e}"))?;
    if let Err(e) = store.save(sid_str, &password) {
        log::error!("could not store the service account's password: {e}");
    }
    Ok((sid, password))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod byte_layout_tests {
    use super::*;

    /// `MaximumLength` must cover the trailing NUL while `Length` excludes it.
    /// Backwards, and `LsaLookupAuthenticationPackage` either truncates the
    /// last real character or reads one byte past the buffer.
    #[test]
    fn lsa_string_length_excludes_the_trailing_nul() {
        let s = lsa_string(b"Negotiate\0");
        assert_eq!(s.Length, 9);
        assert_eq!(s.MaximumLength, 10);
        let bytes = unsafe { std::slice::from_raw_parts(s.Buffer.0, s.Length as usize) };
        assert_eq!(bytes, b"Negotiate");
    }

    /// Unlike `LSA_STRING`, `deny_interactive_and_network_logon`'s rights list
    /// carries no NUL at all.
    #[test]
    fn lsa_unicode_string_round_trips_without_a_nul() {
        let wide: Vec<u16> = "ak-wcp-browser".encode_utf16().collect();
        let s = lsa_unicode_string(&wide);
        assert_eq!(s.Length as usize, wide.len() * 2);
        assert_eq!(s.MaximumLength, s.Length);
        let read = unsafe {
            String::from_utf16_lossy(std::slice::from_raw_parts(
                s.Buffer.0,
                (s.Length / 2) as usize,
            ))
        };
        assert_eq!(read, "ak-wcp-browser");
    }
}
