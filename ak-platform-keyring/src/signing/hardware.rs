//! Non-exportable P-256 keys in the Secure Enclave / TPM 2.0 (or the OS keyring
//! where neither exists), via the `hardware-enclave` crate.

use std::{path::PathBuf, sync::Once};

use hardware_enclave::{
    AccessPolicy, EnclaveConfig, Error, SignerHandle, create_signer, set_service_prefix,
};
use p256::ecdsa::Signature;

use super::{KeyBackend, PublicKey, SigningKey, SigningKeyError, SigningKeyStore};

/// Whether using a key needs the user present.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyPolicy {
    /// Signs without any prompt, e.g. for unattended background renewal.
    #[default]
    Silent,
    /// Every signature needs user authentication (Touch ID, password or PIN).
    UserPresence,
}

impl From<KeyPolicy> for AccessPolicy {
    fn from(p: KeyPolicy) -> Self {
        match p {
            KeyPolicy::Silent => Self::None,
            KeyPolicy::UserPresence => Self::Any,
        }
    }
}

/// A set of hardware-backed keys, separate from other stores'.
///
/// Platform entries (keychain items, Credential Manager targets) are named
/// `<SERVICE_PREFIX>.<name>`, the same namespace as [`crate::service`]. Key
/// metadata goes into `keys_dir`.
pub struct HardwareKeyStore {
    name: String,
    keys_dir: PathBuf,
    policy: KeyPolicy,
}

impl HardwareKeyStore {
    /// `name` must be unique per use, e.g. `"dpop"`.
    pub fn new(name: &str, keys_dir: PathBuf, policy: KeyPolicy) -> Self {
        Self {
            name: name.to_owned(),
            keys_dir,
            policy,
        }
    }

    fn signer(&self, label: &str) -> Result<SignerHandle, SigningKeyError> {
        init();
        let mut config = EnclaveConfig::new(self.name.clone(), label);
        config.keys_dir = Some(self.keys_dir.clone());
        config.access_policy = Some(self.policy.into());
        create_signer(&config).map_err(map_err)
    }
}

#[expect(
    clippy::missing_trait_methods,
    reason = "open_or_generate's default is all this store needs"
)]
impl SigningKeyStore for HardwareKeyStore {
    fn open(&self, label: &str) -> Result<Box<dyn SigningKey>, SigningKeyError> {
        let signer = self.signer(label)?;
        if !signer.key_exists(label).map_err(map_err)? {
            return Err(SigningKeyError::NotFound);
        }
        Ok(Box::new(HardwareSigningKey {
            signer,
            label: label.to_owned(),
        }))
    }

    fn generate(&self, label: &str) -> Result<Box<dyn SigningKey>, SigningKeyError> {
        let signer = self.signer(label)?;
        if signer.key_exists(label).map_err(map_err)? {
            signer.delete_key(label).map_err(map_err)?;
        }
        signer
            .generate_key(label, self.policy.into())
            .map_err(map_err)?;
        Ok(Box::new(HardwareSigningKey {
            signer,
            label: label.to_owned(),
        }))
    }

    fn delete(&self, label: &str) -> Result<(), SigningKeyError> {
        let signer = self.signer(label)?;
        if signer.key_exists(label).map_err(map_err)? {
            signer.delete_key(label).map_err(map_err)?;
        }
        Ok(())
    }
}

struct HardwareSigningKey {
    signer: SignerHandle,
    label: String,
}

impl SigningKey for HardwareSigningKey {
    fn backend(&self) -> KeyBackend {
        KeyBackend::Hardware
    }

    fn public_key(&self) -> Result<PublicKey, SigningKeyError> {
        let sec1 = self.signer.public_key(&self.label).map_err(map_err)?;
        PublicKey::from_sec1_bytes(&sec1).map_err(|e| SigningKeyError::Other(eyre::eyre!(e)))
    }

    fn sign(&self, data: &[u8]) -> Result<Vec<u8>, SigningKeyError> {
        let der = self.signer.sign(&self.label, data).map_err(map_err)?;
        let sig = Signature::from_der(&der).map_err(|e| SigningKeyError::Other(eyre::eyre!(e)))?;
        Ok(sig.to_bytes().to_vec())
    }
}

fn map_err(e: Error) -> SigningKeyError {
    match e {
        Error::NotAvailable => SigningKeyError::NotAvailable,
        Error::KeyNotFound { .. } => SigningKeyError::NotFound,
        other => SigningKeyError::Other(eyre::eyre!(other)),
    }
}

/// Sets the service prefix before the first key operation. It is
/// process-global in `hardware-enclave` and can only be set once, so all
/// stores share it.
fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        if let Err(e) = set_service_prefix(crate::SERVICE_PREFIX) {
            tracing::warn!("failed to set hardware-enclave service prefix: {e}");
        }
    });
}
