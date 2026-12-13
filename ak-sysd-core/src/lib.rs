//! An in-process sysd for platforms without a system daemon (iOS, Android), embedded via uniffi,
//! plus the endpoint-device helpers ak-sysd shares with it.
//!
//! [`Sysd`] holds the device's enrollment (persisted by the host through [`DeviceStore`]),
//! checks in with authentik on the interval the server configures, and proves the device to
//! endpoint stages that the host renders in a web view with short-lived device-signed JWTs.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use authentik_client::{
    apis::{
        configuration::Configuration,
        endpoints_api::{
            endpoints_agents_connectors_agent_config_retrieve,
            endpoints_agents_connectors_check_in_create,
            endpoints_agents_connectors_enroll_create,
        },
    },
    models::EnrollRequest,
};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::runtime::Runtime;
use url::Url;

uniffi::setup_scaffolding!();

/// Audience the endpoint stage expects on device-signed tokens.
pub const ENDPOINT_AUDIENCE: &str = "goauthentik.io/platform/endpoint";
/// Lifetime of a device-signed token; the stage rejects longer ones.
const TOKEN_LIFETIME_SECS: u64 = 300;
/// How long fetched endpoint flows are trusted before asking the server again.
const FLOWS_TTL: Duration = Duration::from_secs(300);
/// Check-in interval when the server doesn't set one (same as ak-sysd).
const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 30 * 60;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum SysdError {
    #[error("device not enrolled")]
    NotEnrolled,
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("request failed: {0}")]
    Http(String),
    #[error("device store failed: {0}")]
    Store(String),
}

impl From<uniffi::UnexpectedUniFFICallbackError> for SysdError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Store(e.reason)
    }
}

/// Secure storage the host provides for the enrollment (Keychain on iOS, Keystore-backed on
/// Android). It holds the device token, so it must not be readable by other apps.
#[uniffi::export(with_foreign)]
pub trait DeviceStore: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, data: String) -> Result<(), SysdError>;
}

/// What [`DeviceStore`] persists. Field names match what the iOS app stored before this crate
/// owned enrollment, so existing enrollments keep working.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Enrollment {
    #[serde(rename = "authentikURL")]
    authentik_url: String,
    /// Sent as the device serial at enrollment; the `iss` of device-signed tokens.
    device_identifier: String,
    device_token: String,
}

#[derive(uniffi::Object)]
pub struct Sysd {
    store: Arc<dyn DeviceStore>,
    /// Runs the check-in loop; `None` only while dropping.
    rt: Option<Runtime>,
    started: AtomicBool,
    flows: Mutex<Option<(Vec<String>, Instant)>>,
}

impl Drop for Sysd {
    fn drop(&mut self) {
        // The last reference may go away inside an async call, where a blocking drop panics.
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl Sysd {
    #[uniffi::constructor]
    pub fn new(store: Arc<dyn DeviceStore>) -> Result<Arc<Self>, SysdError> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| SysdError::Invalid(e.to_string()))?;
        Ok(Arc::new(Self {
            store,
            rt: Some(rt),
            started: AtomicBool::new(false),
            flows: Mutex::new(None),
        }))
    }

    /// The authentik instance this device is enrolled with.
    pub fn authentik_url(&self) -> Option<String> {
        self.enrollment().ok().map(|e| e.authentik_url)
    }

    /// Exchanges a one-time registration token for this device's token and persists it,
    /// replacing any existing enrollment, then checks in.
    pub async fn enroll(
        &self,
        authentik_url: String,
        registration_token: String,
        device_identifier: String,
        device_name: String,
    ) -> Result<(), SysdError> {
        let cfg = api_config(&authentik_url, &format!("Bearer {registration_token}"))?;
        let res = endpoints_agents_connectors_enroll_create(
            &cfg,
            EnrollRequest::new(device_identifier.clone(), device_name),
        )
        .await
        .map_err(|e| SysdError::Http(e.to_string()))?;
        let enrollment = Enrollment {
            authentik_url,
            device_identifier,
            device_token: res.token,
        };
        self.store.save(
            serde_json::to_string(&enrollment).map_err(|e| SysdError::Invalid(e.to_string()))?,
        )?;
        *self.flows.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Err(e) = self.check_in().await {
            tracing::warn!("check-in after enrollment failed: {e}");
        }
        Ok(())
    }

    /// Sends device facts to authentik and returns the seconds until the next check-in is due.
    pub async fn check_in(&self) -> Result<u64, SysdError> {
        let e = self.enrollment()?;
        let cfg = device_api(&e)?;
        let remote = endpoints_agents_connectors_agent_config_retrieve(&cfg)
            .await
            .map_err(|e| SysdError::Http(e.to_string()))?;
        *self.flows.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((remote.endpoint_flows, Instant::now()));
        let facts = tokio::task::spawn_blocking(ak_platform_facts::gather)
            .await
            .map_err(|e| SysdError::Invalid(e.to_string()))?;
        endpoints_agents_connectors_check_in_create(&cfg, Some(facts))
            .await
            .map_err(|e| SysdError::Http(e.to_string()))?;
        Ok(u64::try_from(remote.refresh_interval)
            .ok()
            .filter(|s| *s > 0)
            .unwrap_or(DEFAULT_REFRESH_INTERVAL_SECS))
    }

    /// Checks in now and then on the server's interval until this `Sysd` is dropped. Calling it
    /// again is a no-op. Mobile OSes suspend background apps, so the host should also call
    /// [`Self::check_in`] from its own background scheduler.
    pub fn start(self: Arc<Self>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(rt) = &self.rt else { return };
        let this = Arc::downgrade(&self);
        rt.spawn(async move {
            loop {
                let Some(sysd) = this.upgrade() else { return };
                let delay = sysd.check_in().await.unwrap_or_else(|e| {
                    tracing::warn!("check-in failed: {e}");
                    DEFAULT_REFRESH_INTERVAL_SECS
                });
                drop(sysd);
                let jitter = u64::try_from(uuid::Uuid::new_v4().as_u128() % 30).unwrap_or(0);
                tokio::time::sleep(Duration::from_secs(delay + jitter)).await;
            }
        });
    }

    /// Whether `url` is a flow with an endpoint stage on the instance this device is enrolled
    /// with, i.e. one the host should render itself and prove the device to.
    pub async fn is_endpoint_flow(&self, url: String) -> Result<bool, SysdError> {
        let e = self.enrollment()?;
        let cached = self
            .flows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|(_, fetched)| fetched.elapsed() < FLOWS_TTL);
        let flows = if let Some((flows, _)) = cached {
            flows
        } else {
            let remote = endpoints_agents_connectors_agent_config_retrieve(&device_api(&e)?)
                .await
                .map_err(|e| SysdError::Http(e.to_string()))?;
            *self.flows.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((remote.endpoint_flows.clone(), Instant::now()));
            remote.endpoint_flows
        };
        Ok(is_endpoint_flow(&url, &e.authentik_url, &flows))
    }

    /// A fresh single-use JWT proving this device to the endpoint stage, see
    /// [`sign_endpoint_token`].
    pub fn sign_endpoint_token(&self) -> Result<String, SysdError> {
        let e = self.enrollment()?;
        sign_endpoint_token(&e.device_token, &e.device_identifier)
    }
}

impl Sysd {
    fn enrollment(&self) -> Result<Enrollment, SysdError> {
        let data = self.store.load().ok_or(SysdError::NotEnrolled)?;
        serde_json::from_str(&data).map_err(|_| SysdError::NotEnrolled)
    }
}

/// Hex SHA-256 of the device token (the `X-Authentik-Platform-Auth-DTH` header).
pub fn device_token_hash(device_token: &str) -> String {
    hex::encode(Sha256::digest(device_token.as_bytes()))
}

/// Whether `url` is `/if/flow/<slug>/` on `authentik_url` for one of `flows`.
pub fn is_endpoint_flow(url: &str, authentik_url: &str, flows: &[String]) -> bool {
    let (Ok(url), Ok(base)) = (Url::parse(url), Url::parse(authentik_url)) else {
        return false;
    };
    if url.origin() != base.origin() {
        return false;
    }
    let prefix = format!("{}/if/flow/", base.path().trim_end_matches('/'));
    url.path()
        .strip_prefix(&prefix)
        .map(|slug| slug.trim_end_matches('/'))
        .is_some_and(|slug| flows.iter().any(|f| f == slug))
}

#[derive(Serialize)]
struct EndpointTokenClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    iat: u64,
    exp: u64,
    /// Random per token, so the stage can accept each token only once.
    jti: String,
}

/// A JWT proving this device to the endpoint stage: HS512 with the device token, `iss` is the
/// device identifier sent at enrollment. Mint a fresh one per flow; each is single-use.
pub fn sign_endpoint_token(
    device_token: &str,
    device_identifier: &str,
) -> Result<String, SysdError> {
    let iat = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| SysdError::Invalid(e.to_string()))?
        .as_secs();
    jsonwebtoken::encode(
        &Header::new(Algorithm::HS512),
        &EndpointTokenClaims {
            iss: device_identifier,
            aud: ENDPOINT_AUDIENCE,
            iat,
            exp: iat + TOKEN_LIFETIME_SECS,
            jti: uuid::Uuid::new_v4().simple().to_string(),
        },
        &EncodingKey::from_secret(device_token.as_bytes())
            .map_err(|e| SysdError::Invalid(e.to_string()))?,
    )
    .map_err(|e| SysdError::Invalid(e.to_string()))
}

fn device_api(e: &Enrollment) -> Result<Configuration, SysdError> {
    api_config(&e.authentik_url, &format!("Bearer+agent {}", e.device_token))
}

fn api_config(authentik_url: &str, authorization: &str) -> Result<Configuration, SysdError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(authorization).map_err(|e| SysdError::Invalid(e.to_string()))?,
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .map_err(|e| SysdError::Http(e.to_string()))?;
    Ok(Configuration {
        base_path: format!("{}/api/v3", authentik_url.trim_end_matches('/')),
        client: reqwest_middleware::ClientBuilder::new(client).build(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use jsonwebtoken::{DecodingKey, Validation, decode};
    use serde_json::Value;

    use super::*;

    #[test]
    fn endpoint_flow_matching() {
        let flows = vec!["default-authentication-flow".to_owned()];
        let m = |url: &str, base: &str| is_endpoint_flow(url, base, &flows);
        let base = "https://ak.example";
        assert!(m(
            "https://ak.example/if/flow/default-authentication-flow/",
            base
        ));
        assert!(m(
            "https://ak.example/if/flow/default-authentication-flow/?next=%2F",
            base
        ));
        assert!(m(
            "https://ak.example/if/flow/default-authentication-flow",
            base
        ));
        assert!(m(
            "https://ak.example/sub/if/flow/default-authentication-flow/",
            "https://ak.example/sub/"
        ));
        assert!(!m(
            "https://ak.example/if/flow/default-enrollment-flow/",
            base
        ));
        assert!(!m(
            "https://ak.example/if/flow/default-authentication-flow/x/",
            base
        ));
        assert!(!m(
            "https://evil.example/if/flow/default-authentication-flow/",
            base
        ));
        assert!(!m(
            "http://ak.example/if/flow/default-authentication-flow/",
            base
        ));
        assert!(!m(
            "https://ak.example/if/flow/default-authentication-flow/",
            "not a url"
        ));
    }

    #[test]
    fn endpoint_token_verifies_with_device_token() {
        let jwt = sign_endpoint_token("device-token", "serial-1").expect("failed to sign token");
        let mut v = Validation::new(Algorithm::HS512);
        v.set_audience(&[ENDPOINT_AUDIENCE]);
        v.set_issuer(&["serial-1"]);
        let claims = decode::<Value>(
            &jwt,
            &DecodingKey::from_secret(b"device-token").expect("failed to build key"),
            &v,
        )
        .expect("failed to verify token")
        .claims;
        let (iat, exp) = (
            claims["iat"].as_u64().expect("missing iat"),
            claims["exp"].as_u64().expect("missing exp"),
        );
        assert_eq!(exp - iat, TOKEN_LIFETIME_SECS);
        assert_eq!(claims["jti"].as_str().expect("missing jti").len(), 32);
        assert_ne!(
            jwt,
            sign_endpoint_token("device-token", "serial-1").expect("failed to sign token")
        );
        assert!(
            decode::<Value>(
                &jwt,
                &DecodingKey::from_secret(b"other").expect("failed to build key"),
                &v
            )
            .is_err()
        );
    }

    #[test]
    fn dth_is_hex_sha256() {
        assert_eq!(
            device_token_hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    struct MemStore(Mutex<Option<String>>);

    impl DeviceStore for MemStore {
        fn load(&self) -> Option<String> {
            self.0.lock().expect("poisoned").clone()
        }

        fn save(&self, data: String) -> Result<(), SysdError> {
            *self.0.lock().expect("poisoned") = Some(data);
            Ok(())
        }
    }

    #[test]
    fn reads_enrollment_stored_by_previous_ios_app() {
        let store = Arc::new(MemStore(Mutex::new(Some(
            r#"{"authentikURL":"https://ak.example","deviceIdentifier":"id-1","deviceToken":"t"}"#
                .to_owned(),
        ))));
        let sysd = Sysd::new(store).expect("failed to build sysd");
        assert_eq!(sysd.authentik_url().as_deref(), Some("https://ak.example"));
        let jwt = sysd.sign_endpoint_token().expect("failed to sign token");
        let mut v = Validation::new(Algorithm::HS512);
        v.set_audience(&[ENDPOINT_AUDIENCE]);
        v.set_issuer(&["id-1"]);
        assert!(decode::<Value>(&jwt, &DecodingKey::from_secret(b"t").expect("key"), &v).is_ok());

        let empty = Sysd::new(Arc::new(MemStore(Mutex::new(None)))).expect("failed to build sysd");
        assert!(matches!(
            empty.sign_endpoint_token(),
            Err(SysdError::NotEnrolled)
        ));
    }
}
