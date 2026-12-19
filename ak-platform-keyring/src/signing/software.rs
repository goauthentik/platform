//! In-memory P-256 keys, for devices without a usable hardware backend.

use p256::{
    SecretKey,
    ecdsa::{Signature, signature::Signer as _},
    elliptic_curve::rand_core::OsRng,
    pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _, LineEnding},
};

use super::{KeyBackend, PublicKey, SigningKey, SigningKeyError};

/// A P-256 key held in process memory. Persist it with [`Self::to_pkcs8_pem`].
pub struct SoftwareSigningKey(SecretKey);

impl SoftwareSigningKey {
    pub fn generate() -> Self {
        Self(SecretKey::random(&mut OsRng))
    }

    /// Serializes the private key as PKCS#8 PEM, for storage.
    pub fn to_pkcs8_pem(&self) -> Result<String, SigningKeyError> {
        Ok(self
            .0
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(|e| SigningKeyError::Other(eyre::eyre!(e)))?
            .to_string())
    }

    /// Parses a key previously serialized with [`Self::to_pkcs8_pem`].
    pub fn from_pkcs8_pem(pem: &str) -> Result<Self, SigningKeyError> {
        Ok(Self(
            SecretKey::from_pkcs8_pem(pem).map_err(|e| SigningKeyError::Other(eyre::eyre!(e)))?,
        ))
    }
}

impl SigningKey for SoftwareSigningKey {
    fn backend(&self) -> KeyBackend {
        KeyBackend::Software
    }

    fn storage(&self) -> String {
        "Software".to_owned()
    }

    fn hardware_protected(&self) -> bool {
        false
    }

    fn public_key(&self) -> Result<PublicKey, SigningKeyError> {
        Ok(self.0.public_key())
    }

    fn sign(&self, data: &[u8]) -> Result<Vec<u8>, SigningKeyError> {
        let sig: Signature = p256::ecdsa::SigningKey::from(&self.0).sign(data);
        Ok(sig.to_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::{VerifyingKey, signature::Verifier as _};

    use super::*;

    #[test]
    fn pkcs8_pem_round_trips() -> Result<(), SigningKeyError> {
        let key = SoftwareSigningKey::generate();
        let key2 = SoftwareSigningKey::from_pkcs8_pem(&key.to_pkcs8_pem()?)?;
        assert_eq!(key.public_key()?, key2.public_key()?);
        Ok(())
    }

    #[test]
    fn signature_verifies() -> Result<(), SigningKeyError> {
        let key = SoftwareSigningKey::generate();
        let raw = key.sign(b"hello")?;
        assert_eq!(raw.len(), 64);
        let sig =
            Signature::from_slice(&raw).map_err(|e| SigningKeyError::Other(eyre::eyre!(e)))?;
        assert!(
            VerifyingKey::from(key.public_key()?)
                .verify(b"hello", &sig)
                .is_ok()
        );
        Ok(())
    }
}
