//! Windows looks up an account's picture in the registry, by SID.
#![expect(unsafe_code, reason = "account and access control FFI")]

use std::{
    io::{ErrorKind, Write as _},
    os::windows::ffi::OsStrExt as _,
    path::{Path, PathBuf},
};

use eyre::{Result, ensure};
use tempfile::NamedTempFile;
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{
            ACL,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, LookupAccountNameW,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SID_NAME_USE,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

use super::{AccountPicture, Current};
use crate::components::session::wts::{WtsQuery as _, sys::Windows};

/// Not Windows' own `Public\AccountPictures`: everyone signed in can write there, so could
/// swap a file or have us write somewhere else.
const PICTURES_DIR: &str = r"C:\ProgramData\Authentik Security Inc\account-pictures";
/// Only SYSTEM and administrators can write. Users can read the files, as programs running
/// as them show the picture too.
const PICTURES_DIR_ACL: PCWSTR = w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OIIO;FR;;;BU)");
const PICTURES_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AccountPicture\Users";
/// The sizes Windows asks for. It scales whatever it's given, so they share one file.
const SIZES: [u32; 11] = [32, 40, 48, 64, 96, 192, 208, 240, 424, 448, 1080];

pub(super) struct Account {
    sid: String,
    dir: PathBuf,
    /// Opens what holds [`PICTURES_KEY`]. Not kept open, as keys can't be shared by threads.
    hive: fn() -> RegKey,
}

impl Account {
    /// The local account logged on to `session_id`.
    pub(super) fn of_session(session_id: u32) -> Result<Self> {
        let user = Windows
            .session_user(session_id)
            .ok_or_else(|| eyre::eyre!("no one is logged on to the session"))?;
        let computer = std::env::var("COMPUTERNAME")?;
        ensure!(
            user.domain.eq_ignore_ascii_case(&computer),
            "not a local account"
        );
        Ok(Self {
            sid: account_sid(&format!(r"{computer}\{}", user.name))?,
            dir: PathBuf::from(PICTURES_DIR),
            hive: || RegKey::predef(HKEY_LOCAL_MACHINE),
        })
    }

    fn key(&self) -> String {
        format!(r"{PICTURES_KEY}\{}", self.sid)
    }

    fn path(&self, extension: &str) -> PathBuf {
        self.dir.join(format!("{}.{extension}", self.sid))
    }
}

#[tonic::async_trait]
impl AccountPicture for Account {
    async fn current(&self) -> Result<Current> {
        let key = match (self.hive)().open_subkey(self.key()) {
            Ok(key) => key,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Current::None),
            Err(e) => return Err(e.into()),
        };
        let mut ours = None;
        for value in key.enum_values() {
            let (name, _) = value?;
            if !name.starts_with("Image") {
                continue;
            }
            let path = PathBuf::from(key.get_value::<String, _>(&name)?);
            if path.parent() != Some(self.dir.as_path()) {
                return Ok(Current::Other);
            }
            ours = Some(path);
        }
        let Some(path) = ours else {
            return Ok(Current::None);
        };
        match std::fs::read(path) {
            Ok(picture) => Ok(Current::Ours(picture)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Current::None),
            Err(e) => Err(e.into()),
        }
    }

    async fn set(&self, picture: &[u8]) -> Result<()> {
        let (extension, other) = if picture.starts_with(b"\x89PNG") {
            ("png", "jpg")
        } else {
            ("jpg", "png")
        };
        std::fs::create_dir_all(&self.dir)?;
        restrict(&self.dir)?;
        let mut file = NamedTempFile::new_in(&self.dir)?;
        file.write_all(picture)?;
        let path = self.path(extension);
        file.persist(&path)?;

        let (key, _disp) = (self.hive)().create_subkey(self.key())?;
        for size in SIZES {
            key.set_value(format!("Image{size}"), &path.as_os_str())?;
        }
        let _ = std::fs::remove_file(self.path(other));
        Ok(())
    }
}

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// Gives `dir` and what is in it the access of [`PICTURES_DIR_ACL`].
fn restrict(dir: &Path) -> Result<()> {
    let dir = wide(dir);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the string is a NUL-terminated literal and `descriptor` a live out-param,
    // freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PICTURES_DIR_ACL,
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )?;
    }
    let (mut present, mut defaulted) = (BOOL::default(), BOOL::default());
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `descriptor` came from the successful call above and outlives `dacl`, which
    // points into it; `dir` is NUL-terminated and alive.
    let result = unsafe {
        GetSecurityDescriptorDacl(
            descriptor,
            &raw mut present,
            &raw mut dacl,
            &raw mut defaulted,
        )
        .and_then(|()| {
            SetNamedSecurityInfoW(
                PCWSTR(dir.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(dacl),
                None,
            )
            .ok()
        })
    };
    // SAFETY: allocated by the conversion above and not used after this.
    unsafe {
        LocalFree(Some(HLOCAL(descriptor.0)));
    }
    Ok(result?)
}

/// String form of the SID of `account`, a `COMPUTER\name`.
fn account_sid(account: &str) -> Result<String> {
    let account = wide(account);
    // The longest a SID gets (SECURITY_MAX_SID_SIZE), aligned for its fields.
    let mut sid = [0_u32; 17];
    let mut sid_len = u32::try_from(size_of_val(&sid))?;
    let mut domain = [0_u16; 256];
    let mut domain_len = 256_u32;
    let mut kind = SID_NAME_USE::default();
    let psid = PSID(sid.as_mut_ptr().cast());
    let mut text = PWSTR::null();
    // SAFETY: every buffer is alive and as long as the length passed with it. `text` is
    // allocated by the conversion, and freed after its one use.
    unsafe {
        LookupAccountNameW(
            None,
            PCWSTR(account.as_ptr()),
            Some(psid),
            &raw mut sid_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut domain_len,
            &raw mut kind,
        )?;
        ConvertSidToStringSidW(psid, &raw mut text)?;
        let sid = text.to_string();
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(sid?)
    }
}

#[cfg(test)]
mod tests {
    use winreg::enums::HKEY_CURRENT_USER;

    use super::*;

    struct RemoveKey(String);

    impl Drop for RemoveKey {
        fn drop(&mut self) {
            let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey(&self.0);
        }
    }

    /// Against the current user's registry, where Windows doesn't look for pictures.
    #[tokio::test]
    async fn sets_and_recognizes_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account {
            sid: format!("ak-test-{}", std::process::id()),
            dir: dir.path().join("pictures"),
            hive: || RegKey::predef(HKEY_CURRENT_USER),
        };
        let _remove = RemoveKey(account.key());
        assert_eq!(account.current().await.unwrap(), Current::None);

        let (png, jpg) = (b"\x89PNG\r\n\x1a\ntest", b"\xff\xd8\xfftest");
        account.set(png).await.unwrap();
        assert_eq!(
            account.current().await.unwrap(),
            Current::Ours(png.to_vec())
        );
        account.set(jpg).await.unwrap();
        assert_eq!(
            account.current().await.unwrap(),
            Current::Ours(jpg.to_vec())
        );
        assert!(!account.path("png").exists());

        let acl = std::process::Command::new("icacls")
            .arg(account.path("jpg"))
            .output()
            .unwrap();
        let acl = String::from_utf8_lossy(&acl.stdout).into_owned();
        assert!(acl.contains(r"BUILTIN\Users:(I)(R)"), "{acl}");

        // What picking one in the settings does.
        let (key, _) = (account.hive)().create_subkey(account.key()).unwrap();
        key.set_value("Image192", &r"C:\Users\Public\AccountPictures\own.jpg")
            .unwrap();
        assert_eq!(account.current().await.unwrap(), Current::Other);
    }

    #[test]
    fn account_sids_resolve() {
        let name = format!(r"{}\{}", std::env::var("COMPUTERNAME").unwrap(), "Guest");
        assert!(account_sid(&name).unwrap().ends_with("-501"));
        assert!(account_sid(r"nonexistent\nobody").is_err());
    }
}
