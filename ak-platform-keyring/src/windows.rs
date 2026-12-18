use std::{
    collections::HashMap,
    ffi::c_void,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use ak_platform::paths::xdg_data_path;
use keyring_core::{CredentialStore, Error::NoEntry};
use windows::Win32::{
    Foundation::{HLOCAL, LocalFree},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

use super::{Accessibility, KeyringError, KeyringStore};

/// Roams with the user profile on a domain. The historic default.
const PERSIST_ENTERPRISE: &str = "Enterprise";
/// `CRED_PERSIST_LOCAL_MACHINE` — stays on this machine.
const PERSIST_LOCAL_MACHINE: &str = "Local";

pub struct WindowsStore {
    store: Mutex<Option<Arc<CredentialStore>>>,
    persistence: &'static str,
}

impl Default for WindowsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsStore {
    pub fn new() -> Self {
        Self {
            store: Mutex::new(None),
            persistence: PERSIST_ENTERPRISE,
        }
    }

    /// A store whose credentials never leave this machine. For secrets that are
    /// meaningless elsewhere — a machine-local account password, say — roaming
    /// them to a domain is pure exposure with no benefit.
    pub fn new_local_machine() -> Self {
        Self {
            store: Mutex::new(None),
            persistence: PERSIST_LOCAL_MACHINE,
        }
    }

    fn storage_dir() -> Result<PathBuf, KeyringError> {
        let path = xdg_data_path("tokens").map_err(KeyringError::Other)?;
        let dir = PathBuf::from(path);
        fs::create_dir_all(&dir).map_err(|e| KeyringError::Other(eyre::Report::from(e)))?;
        Ok(dir)
    }

    fn file_path(service: &str, user: &str) -> Result<PathBuf, KeyringError> {
        let dir = Self::storage_dir()?;
        let filename = format!(
            "{}-{}.bin",
            sanitize_path_component(service),
            sanitize_path_component(user)
        );
        Ok(dir.join(filename))
    }

    fn read_file(service: &str, user: &str) -> Result<Option<String>, KeyringError> {
        let path = Self::file_path(service, user)?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(KeyringError::Other(eyre::Report::from(e)));
            }
        };
        let decrypted = decrypt_bytes(&bytes)?;
        String::from_utf8(decrypted)
            .map_err(|e| KeyringError::Other(eyre::Report::from(e)))
            .map(Some)
    }

    fn write_file(service: &str, user: &str, data: &str) -> Result<(), KeyringError> {
        let path = Self::file_path(service, user)?;
        let encrypted = encrypt_bytes(data.as_bytes())?;
        fs::write(path, encrypted).map_err(|e| KeyringError::Other(eyre::Report::from(e)))
    }

    fn delete_file(service: &str, user: &str) -> Result<(), KeyringError> {
        let path = Self::file_path(service, user)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(KeyringError::Other(eyre::Report::from(e))),
        }
    }

    // Returns the cached native store, creating it on first use.
    fn store(&self) -> Result<Arc<CredentialStore>, KeyringError> {
        let mut guard = self
            .store
            .lock()
            .map_err(|_| KeyringError::Other(eyre::eyre!("windows keyring lock poisoned")))?;
        if let Some(store) = guard.as_ref() {
            return Ok(Arc::clone(store));
        }
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(map_kc)?;
        *guard = Some(Arc::clone(&store));
        Ok(store)
    }

    fn entry(&self, service: &str, user: &str) -> Result<keyring_core::Entry, KeyringError> {
        // "persistence" is one of only two modifiers the backend accepts; it
        // defaults to Enterprise when absent.
        let modifiers = HashMap::from([("persistence", self.persistence)]);
        self.store()?
            .build(service, user, Some(&modifiers))
            .map_err(map_kc)
    }

    /// Credential Manager is synchronous, so these are the real
    /// implementations and the [`KeyringStore`] futures wrap them. Callers
    /// without an async runtime use these directly.
    pub fn get_blocking(&self, service: &str, user: &str) -> Result<String, KeyringError> {
        match self.entry(service, user)?.get_password() {
            Ok(p) => Ok(p),
            Err(NoEntry) => Err(KeyringError::NotFound()),
            Err(e) => Err(map_kc(e)),
        }
    }

    pub fn set_blocking(&self, service: &str, user: &str, data: &str) -> Result<(), KeyringError> {
        match self.entry(service, user)?.set_password(data) {
            Ok(()) => Ok(()),
            Err(NoEntry) => Err(KeyringError::NotFound()),
            Err(e) => Err(map_kc(e)),
        }
    }

    pub fn delete_blocking(&self, service: &str, user: &str) -> Result<(), KeyringError> {
        match self.entry(service, user)?.delete_credential() {
            Ok(()) | Err(NoEntry) => Ok(()),
            Err(e) => Err(map_kc(e)),
        }
    }
}

// Maps a keyring-core error, translating "no storage access" (the Credential Manager
// is unreachable) into `NotAvailable` so callers can distinguish a missing backend.
fn map_kc(e: keyring_core::Error) -> KeyringError {
    match e {
        keyring_core::Error::NoStorageAccess(_) => KeyringError::NotAvailable(),
        e => KeyringError::Other(eyre::Report::from(e)),
    }
}

fn sanitize_path_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

fn should_fallback_to_file(error: &keyring_core::Error) -> bool {
    matches!(error, keyring_core::Error::TooLong(_, _))
}

#[expect(unsafe_code, reason = "DPAPI FFI")]
fn encrypt_bytes(data: &[u8]) -> Result<Vec<u8>, KeyringError> {
    let data_in = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().unwrap_or(u32::MAX),
        pbData: data.as_ptr().cast_mut(),
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `data_in` points at `data`, which outlives the call and is only read;
    // `data_out` is a valid out-parameter.
    let result = unsafe {
        CryptProtectData(
            &raw const data_in,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut data_out,
        )
    };
    if let Err(e) = result {
        return Err(KeyringError::Other(eyre::Report::from(e)));
    }
    #[expect(
        clippy::as_conversions,
        reason = "u32 always fits in usize on Windows targets"
    )]
    // SAFETY: on success, `data_out` describes a buffer of `cbData` bytes allocated by DPAPI.
    let bytes =
        unsafe { std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec() };
    // SAFETY: DPAPI allocated `pbData` with `LocalAlloc`; it is copied above and not used again.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(data_out.pbData.cast::<c_void>())));
    }
    Ok(bytes)
}

#[expect(unsafe_code, reason = "DPAPI FFI")]
fn decrypt_bytes(data: &[u8]) -> Result<Vec<u8>, KeyringError> {
    let data_in = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().unwrap_or(u32::MAX),
        pbData: data.as_ptr().cast_mut(),
    };
    let mut data_out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `data_in` points at `data`, which outlives the call and is only read;
    // `data_out` is a valid out-parameter.
    let result = unsafe {
        CryptUnprotectData(
            &raw const data_in,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut data_out,
        )
    };
    if let Err(e) = result {
        return Err(KeyringError::Other(eyre::Report::from(e)));
    }
    #[expect(
        clippy::as_conversions,
        reason = "u32 always fits in usize on Windows targets"
    )]
    // SAFETY: on success, `data_out` describes a buffer of `cbData` bytes allocated by DPAPI.
    let bytes =
        unsafe { std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize).to_vec() };
    // SAFETY: DPAPI allocated `pbData` with `LocalAlloc`; it is copied above and not used again.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(data_out.pbData.cast::<c_void>())));
    }
    Ok(bytes)
}

impl KeyringStore for WindowsStore {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Credential Manager is synchronous"
    )]
    async fn get(
        &self,
        service: &str,
        user: &str,
        _access: Accessibility,
    ) -> Result<String, KeyringError> {
        match self.entry(service, user)?.get_password() {
            Ok(p) => Ok(p),
            Err(NoEntry) => match Self::read_file(service, user)? {
                Some(p) => Ok(p),
                None => Err(KeyringError::NotFound()),
            },
            Err(e) => Err(map_kc(e)),
        }
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Credential Manager is synchronous"
    )]
    async fn set(
        &self,
        service: &str,
        user: &str,
        _access: Accessibility,
        data: String,
    ) -> Result<(), KeyringError> {
        // A value lives in exactly one place. `get` prefers Credential Manager,
        // so whichever store isn't written to now must be cleared, or a value
        // that moves between them (a token growing past the size limit, or
        // shrinking back under it) would leave a stale copy behind.
        let entry = self.entry(service, user)?;
        match entry.set_password(&data) {
            Ok(()) => Self::delete_file(service, user),
            Err(NoEntry) => Err(KeyringError::NotFound()),
            Err(e) if should_fallback_to_file(&e) => {
                Self::write_file(service, user, &data)?;
                match entry.delete_credential() {
                    Ok(()) | Err(NoEntry) => Ok(()),
                    Err(e) => Err(map_kc(e)),
                }
            }
            Err(e) => Err(map_kc(e)),
        }
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Credential Manager is synchronous"
    )]
    async fn delete(
        &self,
        service: &str,
        user: &str,
        _access: Accessibility,
    ) -> Result<(), KeyringError> {
        match self.entry(service, user)?.delete_credential() {
            Ok(()) | Err(NoEntry) => {}
            Err(e) => return Err(map_kc(e)),
        }
        Self::delete_file(service, user)
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use crate::service;

    #[test]
    fn detects_windows_utf16_limit_errors() {
        assert!(should_fallback_to_file(&keyring_core::Error::TooLong(
            "password encoded as UTF-16".to_string(),
            2560,
        )));
        assert!(!should_fallback_to_file(&keyring_core::Error::NoEntry));
        assert!(!should_fallback_to_file(
            &keyring_core::Error::NoStorageAccess(
                std::io::Error::new(std::io::ErrorKind::Other, "test").into(),
            )
        ));
    }

    #[tokio::test]
    async fn large_payload_falls_back_to_file() {
        let store = WindowsStore::new();
        let service = "test-service";
        let user = "test-user";
        let payload = "x".repeat(5000);

        store
            .set(service, user, Accessibility::User, payload.clone())
            .await
            .unwrap();
        let loaded = store.get(service, user, Accessibility::User).await.unwrap();
        assert_eq!(loaded, payload);
        store
            .delete(service, user, Accessibility::User)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn payload_below_windows_limit_uses_native_store() {
        let store = WindowsStore::new();
        let service = unique_service("native");
        let user = "user";
        let payload = "x".repeat(1000);

        store
            .set(&service, user, Accessibility::User, payload.clone())
            .await
            .unwrap();
        assert!(
            !WindowsStore::file_path(&service, user).unwrap().exists(),
            "payload should not fall back to file storage below the platform limit"
        );
        assert_eq!(store.get_blocking(&service, user).unwrap(), payload);

        store
            .delete(&service, user, Accessibility::User)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn value_moving_between_stores_leaves_no_stale_copy() {
        let store = WindowsStore::new();
        let service = unique_service("move");
        let user = "user";
        let small = "s".repeat(100);
        let large = "l".repeat(5000);
        let file = WindowsStore::file_path(&service, user).unwrap();

        // Native -> file: the old Credential Manager entry must go, or `get`
        // would keep returning it.
        store
            .set(&service, user, Accessibility::User, small.clone())
            .await
            .unwrap();
        store
            .set(&service, user, Accessibility::User, large.clone())
            .await
            .unwrap();
        assert!(file.exists());
        assert!(matches!(
            store.entry(&service, user).unwrap().get_password(),
            Err(NoEntry)
        ));
        assert_eq!(
            store
                .get(&service, user, Accessibility::User)
                .await
                .unwrap(),
            large
        );

        // File -> native: the file must go too.
        store
            .set(&service, user, Accessibility::User, small.clone())
            .await
            .unwrap();
        assert!(!file.exists());
        assert_eq!(
            store
                .get(&service, user, Accessibility::User)
                .await
                .unwrap(),
            small
        );

        store
            .delete(&service, user, Accessibility::User)
            .await
            .unwrap();
    }

    // These hit the real Credential Manager, like the macOS tests hit the real
    // keychain. Unique service names keep concurrent runs from colliding.
    fn unique_service(tag: &str) -> String {
        service(&format!("keyring-test-{tag}-{}", std::process::id()))
    }

    #[test]
    fn enterprise_store_round_trips() {
        let store = WindowsStore::new();
        let service = unique_service("enterprise");
        store.set_blocking(&service, "user", "secret").unwrap();
        assert_eq!(store.get_blocking(&service, "user").unwrap(), "secret");
        store.delete_blocking(&service, "user").unwrap();
        assert!(matches!(
            store.get_blocking(&service, "user"),
            Err(KeyringError::NotFound())
        ));
    }

    #[test]
    fn local_machine_store_round_trips() {
        let store = WindowsStore::new_local_machine();
        let service = unique_service("local");
        store.set_blocking(&service, "user", "secret").unwrap();
        assert_eq!(store.get_blocking(&service, "user").unwrap(), "secret");
        store.delete_blocking(&service, "user").unwrap();
    }

    #[test]
    fn deleting_a_missing_entry_succeeds() {
        let store = WindowsStore::new_local_machine();
        let service = unique_service("absent");
        store.delete_blocking(&service, "user").unwrap();
    }
}
