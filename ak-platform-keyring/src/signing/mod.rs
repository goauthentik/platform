//! Signing keys whose private half may never leave the device.
//!
//! [`SigningKey`] is a P-256 key that signs with ES256, whatever stores it. Two
//! backends exist:
//!
//! - [`hardware::HardwareKeyStore`]: keys generated inside the Secure Enclave (macOS), a TPM 2.0
//!   (Windows, Linux) or, where neither exists, the OS keyring, via the `hardware-enclave` crate.
//!   Their private material can't be exported; the store persists them itself, addressed by label.
//! - [`software::SoftwareSigningKey`]: an in-memory key the caller persists (e.g. as PKCS#8 PEM in
//!   the keyring), for devices without a usable backend.
//!
//! Consumers should only depend on [`SigningKey`], so that they work with
//! either backend.

use std::{error::Error, fmt::Display};

pub use p256::PublicKey;

pub mod hardware;
pub mod software;

/// Who keeps a [`SigningKey`]'s private material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBackend {
    /// The caller: it's in process memory, and the caller stores it.
    Software,
    /// A [`hardware::HardwareKeyStore`], by label; non-exportable. That's a
    /// Secure Enclave or TPM, or the OS keyring where neither is usable, see
    /// [`SigningKey::hardware_protected`].
    Hardware,
}

#[derive(Debug)]
pub enum SigningKeyError {
    /// No usable hardware backend exists on this device.
    NotAvailable,
    /// No key exists with the requested label.
    NotFound,
    Other(eyre::Report),
}

impl Display for SigningKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAvailable => write!(f, "hardware key storage not available"),
            Self::NotFound => write!(f, "signing key not found"),
            Self::Other(e) => e.fmt(f),
        }
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Error for SigningKeyError {}

/// A P-256 key that signs with ES256 (ECDSA over SHA-256).
pub trait SigningKey: Send + Sync {
    fn backend(&self) -> KeyBackend;

    /// Where the private key is kept, for display, e.g. `"Secure Enclave"`.
    fn storage(&self) -> String;

    /// Whether hardware (Secure Enclave, TPM) protects the private key, rather
    /// than only the OS.
    fn hardware_protected(&self) -> bool;

    fn public_key(&self) -> Result<PublicKey, SigningKeyError>;

    /// Signs `data`, hashing it with SHA-256 first. Returns the raw 64-byte
    /// `r || s` signature, as JWS (RFC 7518 section 3.4) expects.
    fn sign(&self, data: &[u8]) -> Result<Vec<u8>, SigningKeyError>;
}

/// Durable [`SigningKey`]s, addressed by label.
pub trait SigningKeyStore: Send + Sync {
    /// Opens an existing key. [`SigningKeyError::NotFound`] if there is none.
    fn open(&self, label: &str) -> Result<Box<dyn SigningKey>, SigningKeyError>;

    /// Generates a new key, replacing any existing key with the same label.
    fn generate(&self, label: &str) -> Result<Box<dyn SigningKey>, SigningKeyError>;

    /// Deletes a key. Succeeds if there is none.
    fn delete(&self, label: &str) -> Result<(), SigningKeyError>;

    /// Opens the key for `label`, generating it if it doesn't exist yet.
    fn open_or_generate(&self, label: &str) -> Result<Box<dyn SigningKey>, SigningKeyError> {
        match self.open(label) {
            Err(SigningKeyError::NotFound) => self.generate(label),
            res => res,
        }
    }
}
