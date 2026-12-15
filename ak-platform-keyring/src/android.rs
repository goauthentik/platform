use std::sync::{Arc, Mutex};

use keyring_core::{CredentialStore, Error::NoEntry};

use super::{Accessibility, KeyringError, KeyringStore};

// ---------------------------------------------------------------------------
// Android: SharedPreferences encrypted with a Keystore key, via
// android-native-keyring-store. It needs ndk-context initialized: the host app calls
// `io.crates.keyring.Keyring.initializeNdkContext(applicationContext)` (exported by the crate)
// at startup. `Accessibility` is ignored.
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct AndroidStore {
    store: Mutex<Option<Arc<CredentialStore>>>,
}

impl AndroidStore {
    pub fn new() -> Self {
        Self::default()
    }

    // Created on first use, so the host can initialize ndk-context after this is constructed.
    fn store(&self) -> Result<Arc<CredentialStore>, KeyringError> {
        let mut guard = self
            .store
            .lock()
            .map_err(|_| KeyringError::Other(eyre::eyre!("android keyring lock poisoned")))?;
        if let Some(store) = guard.as_ref() {
            return Ok(Arc::clone(store));
        }
        let store: Arc<CredentialStore> =
            android_native_keyring_store::Store::new().map_err(map_kc)?;
        *guard = Some(Arc::clone(&store));
        Ok(store)
    }

    fn entry(&self, service: &str, user: &str) -> Result<keyring_core::Entry, KeyringError> {
        self.store()?.build(service, user, None).map_err(map_kc)
    }
}

fn map_kc(e: keyring_core::Error) -> KeyringError {
    match e {
        keyring_core::Error::NoStorageAccess(_) => KeyringError::NotAvailable(),
        e => KeyringError::Other(eyre::Report::from(e)),
    }
}

impl KeyringStore for AndroidStore {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the Android store is synchronous"
    )]
    async fn get(
        &self,
        service: &str,
        user: &str,
        _access: Accessibility,
    ) -> Result<String, KeyringError> {
        match self.entry(service, user)?.get_password() {
            Ok(p) => Ok(p),
            Err(NoEntry) => Err(KeyringError::NotFound()),
            Err(e) => Err(map_kc(e)),
        }
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the Android store is synchronous"
    )]
    async fn set(
        &self,
        service: &str,
        user: &str,
        _access: Accessibility,
        data: String,
    ) -> Result<(), KeyringError> {
        self.entry(service, user)?
            .set_password(&data)
            .map_err(map_kc)
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the Android store is synchronous"
    )]
    async fn delete(
        &self,
        service: &str,
        user: &str,
        _access: Accessibility,
    ) -> Result<(), KeyringError> {
        match self.entry(service, user)?.delete_credential() {
            Ok(()) | Err(NoEntry) => Ok(()),
            Err(e) => Err(map_kc(e)),
        }
    }
}
