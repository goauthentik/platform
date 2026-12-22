//! Creating the local account of someone who has none on this device yet: they sign in
//! through the service account's tile, or "Other user" (see `provider.rs`), and the
//! account is made from their authentik user. Windows builds the profile itself at that
//! account's first logon.
#![expect(unsafe_code, reason = "Win32 FFI glue")]

use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::HLOCAL,
        NetworkManagement::NetManagement::{
            LOCALGROUP_MEMBERS_INFO_0, NERR_UserNotFound, NetApiBufferFree,
            NetLocalGroupAddMembers, NetUserAdd, NetUserDel, NetUserGetInfo, NetUserSetInfo,
            UF_DONT_EXPIRE_PASSWD, UF_SCRIPT, USER_INFO_1, USER_INFO_23, USER_INFO_1011,
            USER_PRIV_USER,
        },
        Security::{Authorization::ConvertStringSidToSidW, LookupAccountSidW, PSID, SID_NAME_USE},
    },
    core::{HRESULT, PCWSTR, PWSTR, w},
};

use crate::syscalls::{self, NetApiStatus as _, wide};

/// The machine's own account database.
pub(crate) trait LocalAccounts {
    /// `None` when there is no such local account.
    fn sid(&self, username: &str) -> windows::core::Result<Option<String>>;

    /// Creates a standard user and returns its SID. Fails if the account exists.
    fn create(
        &self,
        username: &str,
        full_name: &str,
        password: &str,
    ) -> windows::core::Result<String>;
}

/// What authentik knows about whoever just signed in.
pub(crate) trait UserDirectory {
    /// Display name for a new account. Fails when `ak-sysd` is configured not to let
    /// sign-ins create accounts.
    fn full_name(&self, username: &str) -> eyre::Result<String>;
}

/// Longest name Windows allows a local account.
const MAX_ACCOUNT_NAME: usize = 20;

/// Whether an authentik username can be a local account's name as it is. Other names
/// are refused rather than rewritten: two usernames could end up as the same account,
/// and the account's own tile only accepts the username it is named after.
pub(crate) fn is_valid_account_name(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= MAX_ACCOUNT_NAME
        && name.trim() == name
        && !name.ends_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || r#""/\[]:;|=,+*?<>@"#.contains(c))
}

/// The local "Users" group, whose name depends on the system's language.
fn users_group() -> windows::core::Result<Vec<u16>> {
    let mut sid = PSID::default();
    let mut name = [0_u16; 256];
    let mut name_len = 256_u32;
    let mut domain = [0_u16; 256];
    let mut domain_len = 256_u32;
    let mut kind = SID_NAME_USE::default();
    // SAFETY: the SID string is static and NUL-terminated, both buffers are passed with
    // their own length, the other arguments are valid out-parameters, and `sid` is
    // `LocalAlloc`ed by the conversion and freed exactly once.
    unsafe {
        ConvertStringSidToSidW(w!("S-1-5-32-545"), &raw mut sid)?;
        let result = LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &raw mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut domain_len,
            &raw mut kind,
        );
        let _ = windows::Win32::Foundation::LocalFree(Some(HLOCAL(sid.0)));
        result?;
    }
    Ok(name
        .into_iter()
        .take_while(|c| *c != 0)
        .chain(std::iter::once(0))
        .collect())
}

/// Membership in "Users" is what lets the account log on and puts it on the logon screen.
fn add_to_users(username: &str) -> windows::core::Result<()> {
    let group = users_group()?;
    let sid = syscalls::account_sid(&format!(
        "{}\\{username}",
        std::env::var("COMPUTERNAME").unwrap_or_default()
    ))?;
    let member = LOCALGROUP_MEMBERS_INFO_0 {
        lgrmi0_sid: PSID(sid.as_ptr().cast_mut().cast::<c_void>()),
    };
    // SAFETY: `group` is NUL-terminated, level 0 matches the one `member`, and it and
    // the SID it points at outlive the call.
    unsafe {
        NetLocalGroupAddMembers(
            PCWSTR::null(),
            PCWSTR(group.as_ptr()),
            0,
            (&raw const member).cast::<u8>(),
            1,
        )
    }
    .ok()
}

fn set_full_name(username: &str, full_name: &str) -> windows::core::Result<()> {
    let username = wide(username);
    let full_name = wide(full_name);
    let info = USER_INFO_1011 {
        usri1011_full_name: PWSTR(full_name.as_ptr().cast_mut()),
    };
    // SAFETY: both strings are NUL-terminated and, like `info`, outlive the call, which
    // only reads them; level 1011 matches `info`'s type.
    unsafe {
        NetUserSetInfo(
            PCWSTR::null(),
            PCWSTR(username.as_ptr()),
            1011,
            (&raw const info).cast::<u8>(),
            None,
        )
    }
    .ok()
}

impl LocalAccounts for syscalls::RealSyscalls {
    fn sid(&self, username: &str) -> windows::core::Result<Option<String>> {
        let username = wide(username);
        let mut buf: *mut u8 = std::ptr::null_mut();
        // SAFETY: `username` is NUL-terminated and `buf` a valid out-parameter.
        let status =
            unsafe { NetUserGetInfo(PCWSTR::null(), PCWSTR(username.as_ptr()), 23, &raw mut buf) };
        if status == NERR_UserNotFound {
            return Ok(None);
        }
        status.ok()?;
        // SAFETY: the call succeeded, so `buf` holds a `USER_INFO_23` whose SID lives in
        // the same allocation, which is freed exactly once, after the last read.
        unsafe {
            let sid = buf.cast::<USER_INFO_23>().read_unaligned().usri23_user_sid;
            let sid = syscalls::psid_to_string(sid);
            let _ = NetApiBufferFree(Some(buf.cast::<c_void>().cast_const()));
            sid.map(Some)
        }
    }

    fn create(
        &self,
        username: &str,
        full_name: &str,
        password: &str,
    ) -> windows::core::Result<String> {
        let username_wide = wide(username);
        let password_wide = wide(password);
        let info = USER_INFO_1 {
            usri1_name: PWSTR(username_wide.as_ptr().cast_mut()),
            usri1_password: PWSTR(password_wide.as_ptr().cast_mut()),
            usri1_priv: USER_PRIV_USER,
            // Nobody ever types this password, so nobody could renew it either.
            usri1_flags: UF_SCRIPT | UF_DONT_EXPIRE_PASSWD,
            ..Default::default()
        };
        // SAFETY: both strings are NUL-terminated and, like `info`, outlive the call,
        // which only reads them; level 1 matches `info`'s type.
        unsafe { NetUserAdd(PCWSTR::null(), 1, (&raw const info).cast::<u8>(), None) }.ok()?;

        let sid = add_to_users(username).and_then(|()| {
            self.sid(username)?
                .ok_or_else(|| HRESULT::from_win32(NERR_UserNotFound).into())
        });
        if sid.is_err() {
            // Half an account would block the next attempt.
            // SAFETY: `username_wide` is NUL-terminated and outlives the call.
            let removed =
                unsafe { NetUserDel(PCWSTR::null(), PCWSTR(username_wide.as_ptr())) }.ok();
            if let Err(e) = removed {
                log::error!("could not remove the incomplete account '{username}': {e}");
            }
        } else if let Err(e) = set_full_name(username, full_name) {
            log::warn!("could not set the display name of '{username}': {e}");
        }
        sid
    }
}

pub(crate) struct SysdDirectory;

impl UserDirectory for SysdDirectory {
    fn full_name(&self, username: &str) -> eyre::Result<String> {
        crate::sysd::sys_new_account(username)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn only_names_windows_accepts_are_valid() {
        for name in [
            "alice",
            "Alice",
            "alice.smith",
            "alice-1_2",
            "a b",
            "jürgen",
        ] {
            assert!(is_valid_account_name(name), "{name}");
        }
        for name in [
            "",
            " alice",
            "alice.",
            "alice@example.com",
            r"PC\alice",
            "a/b",
            "a\0b",
            "a-username-over-20-ch",
        ] {
            assert!(!is_valid_account_name(name), "{name}");
        }
    }

    #[test]
    fn a_missing_account_has_no_sid() {
        assert_eq!(syscalls::RealSyscalls.sid("ak-no-such-user").unwrap(), None);
    }

    struct RemoveAccount(&'static str);

    impl Drop for RemoveAccount {
        fn drop(&mut self) {
            let name = wide(self.0);
            let _ = unsafe { NetUserDel(PCWSTR::null(), PCWSTR(name.as_ptr())) };
        }
    }

    /// Adds a real account for a moment, so opt-in like the process-level tests (see
    /// `e2e/README.md`). Needs an elevated shell.
    #[test]
    fn a_created_account_can_log_on() {
        use crate::syscalls::{LocalAccountPassword as _, PasswordCheck, RealSyscalls};

        const NAME: &str = "ak-wcp-test-account";
        if std::env::var_os("AK_WCP_E2E").is_none_or(|v| v.is_empty()) {
            eprintln!("skipping a_created_account_can_log_on: set AK_WCP_E2E=1 to run it");
            return;
        }
        assert_eq!(RealSyscalls.sid(NAME).unwrap(), None, "left over account");
        let password = crate::helpers::generate_random_password().unwrap();

        let sid = RealSyscalls
            .create(NAME, "Test Account", &password)
            .unwrap();
        let _remove = RemoveAccount(NAME);

        assert_eq!(RealSyscalls.sid(NAME).unwrap(), Some(sid));
        assert_eq!(
            RealSyscalls.validate(NAME, &password).unwrap(),
            PasswordCheck::Valid
        );
        assert!(RealSyscalls.create(NAME, "", &password).is_err());
        let users = std::process::Command::new("net")
            .args(["user", NAME])
            .output()
            .unwrap();
        let users = String::from_utf8_lossy(&users.stdout);
        assert!(users.contains("Test Account"), "{users}");
        assert!(users.contains("*Users"), "{users}");
    }

    #[test]
    fn the_users_group_resolves() {
        assert!(users_group().unwrap().len() > 1);
    }
}
