//! Shared core of the authentik iOS/Android apps, exposed via uniffi.
//!
//! Built on cloud-gateway's `authenticators/mobile` API; see `ee/mobile/README.md` for the
//! contract. The signing key never enters this crate: it lives in the Secure Enclave /
//! Android Keystore, the app signs the bytes from [`decision_body`] itself.

use std::{collections::HashMap, sync::Arc};

use base64::{Engine as _, prelude::BASE64_STANDARD};
use hpke::{
    Deserializable as _, Kem as _, OpModeR, Serializable as _, aead::ChaCha20Poly1305,
    kdf::HkdfSha256, kem::X25519HkdfSha256,
};
use serde::{Deserialize, Serialize};
use url::Url;

uniffi::setup_scaffolding!();

/// HPKE suite: DHKEM(X25519, HKDF-SHA256), HKDF-SHA256, ChaCha20-Poly1305.
type Kem = X25519HkdfSha256;
/// HPKE `info` for push payloads; the instance must seal with the same value.
pub const PUSH_INFO: &[u8] = b"authentik mobile push v1";
/// Header carrying the decision signature, see [`Device::respond`].
pub const SIGNATURE_HEADER: &str = "X-Authentik-Signature";

/// Errors surfaced to the apps.
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum MobileError {
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("request failed: {0}")]
    Http(String),
    #[error("crypto error: {0}")]
    Crypto(String),
    /// The request expired, was already answered, or never existed (HTTP 404).
    #[error("request expired")]
    Expired,
    /// The device was deleted in authentik or its token revoked (HTTP 401); enroll again.
    #[error("device removed")]
    Removed,
}

impl From<reqwest::Error> for MobileError {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e.to_string())
    }
}

type Result<T> = std::result::Result<T, MobileError>;

/// Android only: lets reqwest verify TLS against the system certificate store, including CAs the
/// user installed. Called once from Kotlin as `App.initTls(context)` before any request.
#[cfg(target_os = "android")]
#[expect(
    unsafe_code,
    reason = "JNI looks the entry point up by its unmangled name"
)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_goauthentik_mobile_App_initTls<'caller>(
    mut env: jni::EnvUnowned<'caller>,
    _class: jni::objects::JClass<'caller>,
    context: jni::objects::JObject<'caller>,
) {
    env.with_env(|env| rustls_platform_verifier::android::init_with_env(env, context))
        .resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Like [`reqwest::Response::error_for_status`], but a 404 becomes [`MobileError::Expired`] and a
/// 401 [`MobileError::Removed`].
fn check(res: reqwest::Response) -> Result<reqwest::Response> {
    match res.status() {
        reqwest::StatusCode::NOT_FOUND => return Err(MobileError::Expired),
        reqwest::StatusCode::UNAUTHORIZED => return Err(MobileError::Removed),
        _ => {}
    }
    Ok(res.error_for_status()?)
}

/// Contents of the enrollment QR code:
/// `authentik://enroll?url=<instance>&device=<device uuid>&token=<one-time token>`
#[derive(Debug, PartialEq, uniffi::Record)]
pub struct Enrollment {
    pub instance_url: String,
    pub device_uuid: String,
    pub token: String,
}

#[uniffi::export]
pub fn parse_enrollment(uri: String) -> Result<Enrollment> {
    let u = Url::parse(&uri).map_err(|e| MobileError::Invalid(e.to_string()))?;
    if u.scheme() != "authentik" || u.host_str() != Some("enroll") {
        return Err(MobileError::Invalid(
            "not an authentik enrollment code".into(),
        ));
    }
    let q: HashMap<_, _> = u.query_pairs().collect();
    let get = |k: &str| {
        q.get(k)
            .map(|v| v.to_string())
            .ok_or_else(|| MobileError::Invalid(format!("missing {k}")))
    };
    let instance_url = get("url")?;
    // Only https instances; a QR code must not be able to point the app at plaintext HTTP.
    if Url::parse(&instance_url).map(|u| u.scheme() == "https") != Ok(true) {
        return Err(MobileError::Invalid("instance url must be https".into()));
    }
    Ok(Enrollment {
        instance_url,
        device_uuid: get("device")?,
        token: get("token")?,
    })
}

/// Raw X25519 keypair for push decryption.
#[derive(uniffi::Record)]
pub struct EncryptionKeyPair {
    pub private_key: Vec<u8>,
    pub public_key: Vec<u8>,
}

/// X25519 keypair the instance seals push payloads to. Store `private_key` in the
/// Keychain (with an access group shared with the Notification Service Extension) /
/// Keystore-backed storage.
#[uniffi::export]
pub fn generate_encryption_key() -> EncryptionKeyPair {
    let (sk, pk) = Kem::gen_keypair();
    EncryptionKeyPair {
        private_key: sk.to_bytes().to_vec(),
        public_key: pk.to_bytes().to_vec(),
    }
}

/// What a push is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum PushKind {
    /// Sign-in request; details come from [`Device::challenge`].
    Mfa,
    /// Event notification; title and body are all there is.
    Notification,
}

/// Decrypted push.
#[derive(Debug, Deserialize, uniffi::Record)]
pub struct PushPayload {
    pub kind: PushKind,
    pub tx_id: String,
    pub title: String,
    pub body: String,
}

/// Open a push; `enc` and `ciphertext` are the base64 `enc`/`ct` fields of the push data.
#[uniffi::export]
pub fn open_push(private_key: Vec<u8>, enc: String, ciphertext: String) -> Result<PushPayload> {
    let crypto = |e: hpke::HpkeError| MobileError::Crypto(e.to_string());
    let b64 = |s: &str| {
        BASE64_STANDARD
            .decode(s)
            .map_err(|e| MobileError::Invalid(e.to_string()))
    };
    let sk = <Kem as hpke::Kem>::PrivateKey::from_bytes(&private_key).map_err(crypto)?;
    let enc = <Kem as hpke::Kem>::EncappedKey::from_bytes(&b64(&enc)?).map_err(crypto)?;
    let pt = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeR::Base,
        &sk,
        &enc,
        PUSH_INFO,
        &b64(&ciphertext)?,
        b"",
    )
    .map_err(crypto)?;
    serde_json::from_slice(&pt).map_err(|e| MobileError::Invalid(e.to_string()))
}

/// Mobile OS of the device.
#[derive(Serialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Android,
}

/// Device details sent at enrollment.
#[derive(Serialize, uniffi::Record)]
pub struct DeviceInfo {
    pub platform: Platform,
    pub os_version: String,
    pub model: String,
    pub hostname: String,
    pub app_version: String,
}

/// cloud-gateway's `MobileDeviceEnrollmentRequest`, plus keys and the push token.
#[derive(Serialize, uniffi::Record)]
pub struct EnrollmentRequest {
    pub device_uid: String,
    pub info: DeviceInfo,
    /// base64 DER SubjectPublicKeyInfo of the hardware P-256 signing key.
    pub signing_key: String,
    /// base64 of [`EncryptionKeyPair::public_key`].
    pub encryption_key: String,
    pub firebase_key: String,
    /// Firebase Installation ID; FCM is replacing tokens with these, so authentik keeps it for later.
    pub firebase_installation_id: String,
}

/// Approximate location of the login attempt.
#[derive(Debug, Deserialize, uniffi::Record)]
pub struct Geo {
    pub lat: f64,
    pub long: f64,
    pub city: Option<String>,
    /// ISO country code.
    pub country: Option<String>,
}

/// A pending authentication, fetched from the instance (never trusted from the push).
#[derive(Debug, Deserialize, uniffi::Record)]
pub struct Challenge {
    pub tx_id: String,
    pub nonce: String,
    pub title: String,
    pub body: String,
    pub client_ip: Option<String>,
    pub geo: Option<Geo>,
    #[serde(default)]
    pub extra: HashMap<String, String>,
    /// Number matching: the user picks the one shown on the login screen.
    pub number_choices: Vec<u32>,
    /// Number matching: the user types the number shown on the login screen.
    #[serde(default)]
    pub number_input: bool,
    /// RFC 3339.
    pub expires_at: String,
}

/// The user's answer to a [`Challenge`].
#[derive(Serialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Accept,
    Deny,
    /// "This wasn't me": deny and flag as suspicious.
    Report,
}

/// Wire format of `receive_response/`.
#[derive(Serialize)]
struct DecisionBody<'a> {
    tx_id: &'a str,
    nonce: &'a str,
    status: &'a Decision,
    number: Option<u32>,
}

/// Exact request body for `receive_response/`. The app signs these bytes (ECDSA P-256 SHA-256,
/// DER) and passes both to [`Device::respond`]; the instance verifies over the raw body, so
/// there is no canonicalization to get wrong.
#[uniffi::export]
pub fn decision_body(challenge: &Challenge, decision: Decision, number: Option<u32>) -> Vec<u8> {
    let body = DecisionBody {
        tx_id: &challenge.tx_id,
        nonce: &challenge.nonce,
        status: &decision,
        number,
    };
    // Serializing a struct of strings/ints cannot fail.
    serde_json::to_vec(&body).unwrap_or_default()
}

/// Base URL of a device's endpoints on an instance.
fn device_url(instance_url: &str, device_uuid: &str) -> Result<Url> {
    let mut base = Url::parse(instance_url).map_err(|e| MobileError::Invalid(e.to_string()))?;
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }
    base.join(&format!("api/v3/authenticators/mobile/{device_uuid}/"))
        .map_err(|e| MobileError::Invalid(e.to_string()))
}

/// Response of `enrollment_callback/`.
#[derive(Debug, Deserialize, uniffi::Record)]
pub struct Enrolled {
    /// Long-lived device token for [`Device::new`].
    pub token: String,
    pub username: Option<String>,
    /// The instance brand's title, e.g. the organisation's name.
    pub brand_title: Option<String>,
    /// Absolute URL of the brand's square icon (favicon).
    pub brand_icon: Option<String>,
    /// Agent device token for [`check_in`]; set when the stage registers phones as endpoint devices.
    #[serde(default)]
    pub agent_token: Option<String>,
    /// The endpoint device's uuid, alongside `agent_token`.
    #[serde(default)]
    pub endpoint_device: Option<String>,
}

/// Exchange the one-time QR token for the long-lived device token.
#[uniffi::export(async_runtime = "tokio")]
pub async fn enroll(enrollment: &Enrollment, request: EnrollmentRequest) -> Result<Enrolled> {
    let url = device_url(&enrollment.instance_url, &enrollment.device_uuid)?
        .join("enrollment_callback/")
        .map_err(|e| MobileError::Invalid(e.to_string()))?;
    Ok(reqwest::Client::new()
        .post(url)
        .bearer_auth(&enrollment.token)
        .json(&request)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// Reports this phone's facts to authentik's agent connector, like ak-sysd's check-in.
/// `device_uid` must be the one sent at enrollment: it's the endpoint device's serial.
#[uniffi::export(async_runtime = "tokio")]
pub async fn check_in(
    instance_url: String,
    agent_token: String,
    device_uid: String,
    info: DeviceInfo,
    screen_lock: bool,
) -> Result<()> {
    use ak_platform_facts::mobile::{MobileInfo, gather};
    use authentik_client::models::DeviceFactsOsFamily;

    let (family, os_name, manufacturer) = match info.platform {
        Platform::Ios => (DeviceFactsOsFamily::IOs, "iOS", Some("Apple".to_owned())),
        Platform::Android => (DeviceFactsOsFamily::Android, "Android", None),
    };
    let facts = gather(MobileInfo {
        family,
        os_name: os_name.to_owned(),
        os_version: info.os_version,
        manufacturer,
        model: info.model,
        serial: device_uid,
        hostname: info.hostname,
        app_version: info.app_version,
        screen_lock,
    });
    let mut url = Url::parse(&instance_url).map_err(|e| MobileError::Invalid(e.to_string()))?;
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    let url = url
        .join("api/v3/endpoints/agents/connectors/check_in/")
        .map_err(|e| MobileError::Invalid(e.to_string()))?;
    reqwest::Client::new()
        .post(url)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("Bearer+agent {agent_token}"),
        )
        .json(&facts)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

/// An enrolled device on one instance. The app may hold several (one per instance).
#[derive(uniffi::Object)]
pub struct Device {
    http: reqwest::Client,
    base: Url,
    token: String,
}

impl Device {
    /// URL of one of this device's endpoints.
    fn url(&self, path: &str) -> Result<Url> {
        self.base
            .join(path)
            .map_err(|e| MobileError::Invalid(e.to_string()))
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl Device {
    #[uniffi::constructor]
    pub fn new(instance_url: String, device_uuid: String, token: String) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            http: reqwest::Client::new(),
            base: device_url(&instance_url, &device_uuid)?,
            token,
        }))
    }

    /// Call whenever the FCM token rotates.
    pub async fn set_notification_key(
        &self,
        firebase_key: String,
        firebase_installation_id: String,
    ) -> Result<()> {
        let res = self
            .http
            .post(self.url("set_notification_key/")?)
            .bearer_auth(&self.token)
            .json(&serde_json::json!({
                "firebase_key": firebase_key,
                "firebase_installation_id": firebase_installation_id,
            }))
            .send()
            .await?;
        check(res)?;
        Ok(())
    }

    /// Requests still waiting for this device, newest first; for pushes that never arrived.
    pub async fn pending(&self) -> Result<Vec<Challenge>> {
        let res = self
            .http
            .get(self.url("pending/")?)
            .bearer_auth(&self.token)
            .send()
            .await?;
        Ok(check(res)?.json().await?)
    }

    pub async fn challenge(&self, tx_id: String) -> Result<Challenge> {
        let mut url = self.url("challenge/")?;
        url.query_pairs_mut().append_pair("tx_id", &tx_id);
        let res = self.http.get(url).bearer_auth(&self.token).send().await?;
        Ok(check(res)?.json().await?)
    }

    /// `body` from [`decision_body`], `signature` its DER ECDSA signature.
    pub async fn respond(&self, body: Vec<u8>, signature: Vec<u8>) -> Result<()> {
        let res = self
            .http
            .post(self.url("receive_response/")?)
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(SIGNATURE_HEADER, BASE64_STANDARD.encode(signature))
            .body(body)
            .send()
            .await?;
        check(res)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_qr() {
        let e = parse_enrollment(
            "authentik://enroll?url=https%3A%2F%2Fak.example.com&device=d1&token=t1".into(),
        );
        assert!(matches!(e, Ok(ref e) if *e == Enrollment {
            instance_url: "https://ak.example.com".into(),
            device_uuid: "d1".into(),
            token: "t1".into(),
        }));
        assert!(
            parse_enrollment("authentik://enroll?url=http%3A%2F%2Fak&device=d&token=t".into())
                .is_err()
        );
        assert!(
            parse_enrollment("https://enroll?url=https%3A%2F%2Fak&device=d&token=t".into())
                .is_err()
        );
        assert!(
            parse_enrollment("authentik://enroll?url=https%3A%2F%2Fak&device=d".into()).is_err()
        );
    }

    #[test]
    fn device_urls() {
        for base in ["https://ak.example.com", "https://ak.example.com/"] {
            let u = device_url(base, "d1").map(|u| u.to_string());
            assert_eq!(
                u.ok().as_deref(),
                Some("https://ak.example.com/api/v3/authenticators/mobile/d1/")
            );
        }
        let u = device_url("https://example.com/authentik", "d1").map(|u| u.to_string());
        assert_eq!(
            u.ok().as_deref(),
            Some("https://example.com/authentik/api/v3/authenticators/mobile/d1/")
        );
    }

    #[test]
    fn push_roundtrip() -> Result<()> {
        let keys = generate_encryption_key();
        let pk = <Kem as hpke::Kem>::PublicKey::from_bytes(&keys.public_key)
            .map_err(|e| MobileError::Crypto(e.to_string()))?;
        let msg = br#"{"kind":"mfa","tx_id":"tx","title":"Login","body":"Approve?"}"#;
        let (enc, ct) = hpke::single_shot_seal::<ChaCha20Poly1305, HkdfSha256, Kem>(
            &hpke::OpModeS::Base,
            &pk,
            PUSH_INFO,
            msg,
            b"",
        )
        .map_err(|e| MobileError::Crypto(e.to_string()))?;
        let enc = BASE64_STANDARD.encode(enc.to_bytes());
        let p = open_push(
            keys.private_key.clone(),
            enc.clone(),
            BASE64_STANDARD.encode(&ct),
        )?;
        assert_eq!((p.tx_id.as_str(), p.title.as_str()), ("tx", "Login"));
        assert_eq!(p.kind, PushKind::Mfa);

        // Tampered ciphertext and a different recipient key must both fail.
        let mut bad = ct.clone();
        bad[0] ^= 1;
        assert!(open_push(keys.private_key, enc.clone(), BASE64_STANDARD.encode(&bad)).is_err());
        let other = generate_encryption_key();
        assert!(open_push(other.private_key, enc, BASE64_STANDARD.encode(&ct)).is_err());
        Ok(())
    }

    #[test]
    fn decision_body_shape() {
        let c = Challenge {
            tx_id: "tx".into(),
            nonce: "n".into(),
            title: String::new(),
            body: String::new(),
            client_ip: None,
            geo: None,
            extra: HashMap::new(),
            number_choices: vec![],
            number_input: false,
            expires_at: String::new(),
        };
        assert_eq!(
            decision_body(&c, Decision::Report, Some(42)),
            br#"{"tx_id":"tx","nonce":"n","status":"report","number":42}"#
        );
    }
}
