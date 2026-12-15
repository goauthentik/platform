use std::sync::OnceLock;

use core_foundation::{
    base::TCFType as _,
    string::{CFString, CFStringRef},
};
use security_framework::passwords::{
    PasswordOptions, delete_generic_password_options, generic_password,
    set_generic_password_options,
};

const MACOS_KEYCHAIN_GROUP: &str = "group.232G855Y8N.io.goauthentik.platform.shared";

static ACCESS_GROUP: OnceLock<String> = OnceLock::new();

/// Overrides the keychain access group.
///
/// For apps whose app group differs from the release one (debug builds use a different bundle
/// prefix). Must be called before the first keychain access; later calls are ignored.
pub fn set_access_group(group: String) {
    let _ = ACCESS_GROUP.set(group);
}

/// `errSecItemNotFound`
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
/// `errSecNoSuchKeychain`
const ERR_SEC_NO_SUCH_KEYCHAIN: i32 = -25291;
/// `errSecInteractionNotAllowed`: the item exists but is unreadable in this session
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

// ---------------------------------------------------------------------------
// macOS release: call Security.framework directly via security-framework.
//
// The "protected" store (apple-native-keyring-store) sets
// kSecUseDataProtectionKeychain=true, which routes items to the Data
// Protection Keychain and attaches a SecAccessControl object.
// ---------------------------------------------------------------------------

#[link(name = "Security", kind = "framework")]
#[expect(unsafe_code, reason = "Security.framework constants")]
unsafe extern "C" {
    static kSecAttrAccessibleAfterFirstUnlock: CFStringRef;
    static kSecAttrAccessibleWhenUnlocked: CFStringRef;
}

use super::{Accessibility, KeyringError, KeyringStore};

#[derive(Default)]
pub struct MacosStore;

impl MacosStore {
    pub fn new() -> Self {
        Self
    }

    #[expect(unsafe_code, reason = "reads Security.framework constants")]
    fn build_options(service: &str, user: &str, access: &Accessibility) -> PasswordOptions {
        let mut options = PasswordOptions::new_generic_password(service, user);
        options.set_access_group(
            ACCESS_GROUP
                .get()
                .map_or(MACOS_KEYCHAIN_GROUP, String::as_str),
        );
        // Set kSecAttrAccessible (the attribute key is "pdmn" internally).
        // Using this simple attribute — rather than kSecAttrAccessControl with a
        // SecAccessControl object — means no TouchID prompt is ever attached to
        // the item, matching what go-keychain does.
        // SAFETY: immutable `CFStringRef` constants exported by Security.framework, which is
        // linked and initialized before any of our code runs.
        let accessible_val = unsafe {
            match access {
                Accessibility::User => kSecAttrAccessibleAfterFirstUnlock,
                Accessibility::Always => kSecAttrAccessibleWhenUnlocked,
            }
        };
        #[expect(
            deprecated,
            reason = "`PasswordOptions::query` is the only way to set kSecAttrAccessible"
        )]
        // SAFETY: `accessible_val` is a valid, static CFString constant; the get rule retains
        // it for the wrapper.
        unsafe {
            options.query.push((
                CFString::from("pdmn"),
                CFString::wrap_under_get_rule(accessible_val).into_CFType(),
            ));
        }
        options
    }
}

impl KeyringStore for MacosStore {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Security.framework keychain calls are synchronous"
    )]
    async fn get(
        &self,
        service: &str,
        user: &str,
        access: Accessibility,
    ) -> Result<String, KeyringError> {
        let options = Self::build_options(service, user, &access);
        match generic_password(options) {
            Ok(bytes) => {
                String::from_utf8(bytes).map_err(|e| KeyringError::Other(eyre::Report::from(e)))
            }
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Err(KeyringError::NotFound()),
            Err(e) if e.code() == ERR_SEC_NO_SUCH_KEYCHAIN => Err(KeyringError::NotAvailable()),
            Err(e) if e.code() == ERR_SEC_INTERACTION_NOT_ALLOWED => {
                Err(KeyringError::NotAccessible())
            }
            Err(e) => Err(KeyringError::Other(eyre::Report::from(e))),
        }
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Security.framework keychain calls are synchronous"
    )]
    async fn set(
        &self,
        service: &str,
        user: &str,
        access: Accessibility,
        data: String,
    ) -> Result<(), KeyringError> {
        let options = Self::build_options(service, user, &access);
        match set_generic_password_options(data.as_bytes(), options) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERR_SEC_NO_SUCH_KEYCHAIN => Err(KeyringError::NotAvailable()),
            Err(e) => Err(KeyringError::Other(eyre::Report::from(e))),
        }
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "Security.framework keychain calls are synchronous"
    )]
    async fn delete(
        &self,
        service: &str,
        user: &str,
        access: Accessibility,
    ) -> Result<(), KeyringError> {
        let options = Self::build_options(service, user, &access);
        match delete_generic_password_options(options) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(e) if e.code() == ERR_SEC_NO_SUCH_KEYCHAIN => Err(KeyringError::NotAvailable()),
            Err(e) => Err(KeyringError::Other(eyre::Report::from(e))),
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
pub mod tests {
    use super::*;
    use crate::service;

    #[tokio::test]
    async fn full() {
        let store = MacosStore::new();
        store
            .set(
                &service("foo"),
                "bar",
                Accessibility::User,
                "baz".to_owned(),
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .get(&service("foo"), "bar", Accessibility::User)
                .await
                .unwrap(),
            "baz"
        );
    }
}
