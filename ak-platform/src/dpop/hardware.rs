//! Hardware-backed (Secure Enclave / TPM 2.0 / OS keyring) P-256 signing keys,
//! via the `hardware-enclave` crate.

use std::{fmt::Display, path::PathBuf, sync::Once};

use hardware_enclave::{AccessPolicy, EnclaveConfig, Error, create_signer, set_service_prefix};

use crate::paths::xdg_config_path;

/// Reverse-DNS prefix for keychain / Credential Manager entries, matching
/// `ak_platform_keyring::service` so all agent secrets share one namespace.
#[cfg(debug_assertions)]
const SERVICE_PREFIX: &str = "io.goauthentik.agent-debug";
#[cfg(not(debug_assertions))]
const SERVICE_PREFIX: &str = "io.goauthentik.agent";

/// `hardware-enclave` app name: entries end up as `<SERVICE_PREFIX>.dpop`.
const APP_NAME: &str = "dpop";

/// A P-256 signing key backed by the platform's hardware security module.
/// Private key material never leaves the enclave; only signing operations
/// and the public key are ever produced.
pub struct HardwareSigningKey {
    signer: hardware_enclave::SignerHandle,
    label: String,
}

#[derive(Debug)]
pub enum HardwareKeyError {
    /// No usable Secure Enclave / TPM / keyring backend exists on this device.
    NotAvailable,
    Other(eyre::Report),
}

impl Display for HardwareKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAvailable => write!(f, "hardware key storage not available"),
            Self::Other(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for HardwareKeyError {}

fn map_err(e: Error) -> HardwareKeyError {
    match e {
        Error::NotAvailable => HardwareKeyError::NotAvailable,
        other => HardwareKeyError::Other(eyre::eyre!(other)),
    }
}

/// Sets the service prefix before the first key operation. The prefix is
/// process-global in `hardware-enclave` and can only be set once.
fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        if let Err(e) = set_service_prefix(SERVICE_PREFIX) {
            tracing::warn!("failed to set hardware-enclave service prefix: {e}");
        }
    });
}

impl HardwareSigningKey {
    /// Opens the key for `label` if it already exists, generating it otherwise.
    ///
    /// Generation uses `AccessPolicy::None` (no biometric/PIN prompt): this key
    /// signs silently on every background token refresh, so gating it behind
    /// user presence would break unattended renewal.
    pub fn open_or_generate(label: &str) -> Result<Self, HardwareKeyError> {
        init();
        let mut config = EnclaveConfig::new(APP_NAME, label);
        config.keys_dir = Some(PathBuf::from(
            xdg_config_path("dpop-keys").map_err(HardwareKeyError::Other)?,
        ));
        let signer = create_signer(&config).map_err(map_err)?;
        match signer.public_key(label) {
            Ok(_) => {}
            Err(Error::KeyNotFound { .. }) => {
                signer
                    .generate_key(label, AccessPolicy::None)
                    .map_err(map_err)?;
            }
            Err(e) => return Err(map_err(e)),
        }
        Ok(Self {
            signer,
            label: label.to_owned(),
        })
    }

    /// The uncompressed SEC1 public key: `0x04 || X (32 bytes) || Y (32 bytes)`.
    pub fn public_key_sec1(&self) -> Result<Vec<u8>, HardwareKeyError> {
        self.signer.public_key(&self.label).map_err(map_err)
    }

    /// Sign `data` (SHA-256 applied internally by the enclave). Returns a
    /// DER-encoded ECDSA P-256 signature.
    pub fn sign_der(&self, data: &[u8]) -> Result<Vec<u8>, HardwareKeyError> {
        self.signer.sign(&self.label, data).map_err(map_err)
    }
}
