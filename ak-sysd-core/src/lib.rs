//! An in-process sysd for platforms without a system daemon (iOS, Android), embedded via uniffi,
//! plus the endpoint-device helpers ak-sysd shares with it.
//!
//! [`Sysd`] holds the device's enrollment (persisted in the platform keyring),
//! checks in with authentik on the interval the server configures, and proves the device to
//! endpoint stages that the host renders in a web view with short-lived device-signed JWTs.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ak_platform_keyring::{Accessibility, KeyringError, KeyringStore as _};
use authentik_client::{
    apis::{
        configuration::Configuration,
        endpoints_api::{
            endpoints_agents_connectors_agent_config_retrieve,
            endpoints_agents_connectors_check_in_create, endpoints_agents_connectors_enroll_create,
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
    #[error("keyring failed: {0}")]
    Keyring(String),
}

/// Keyring entry holding the [`Enrollment`]s; the iOS SSO extension reads the ones its container
/// app wrote through the shared keychain access group.
const KEYRING_USER: &str = "default";

fn keyring_service() -> String {
    ak_platform_keyring::service("device")
}

/// This device's enrollment with one authentik instance.
#[derive(Clone, Serialize, Deserialize)]
struct Enrollment {
    authentik_url: String,
    /// Sent as the device serial at enrollment; the `iss` of device-signed tokens.
    device_identifier: String,
    device_token: String,
}

/// What the keyring stores; `One` is the format from before several instances were supported.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Many(Vec<Enrollment>),
    One(Enrollment),
}

#[derive(uniffi::Object)]
pub struct Sysd {
    /// Runs the check-in loop; `None` only while dropping.
    rt: Option<Runtime>,
    started: AtomicBool,
    /// Endpoint flows per instance, keyed by authentik URL.
    flows: Mutex<HashMap<String, (Vec<String>, Instant)>>,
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
    /// On Android, the host must first call
    /// `io.crates.keyring.Keyring.initializeNdkContext(applicationContext)` so the keyring can
    /// reach the Keystore.
    ///
    /// `keychain_group` is the app group the enrollments are shared through on Apple platforms
    /// (defaults to the release one); other platforms ignore it.
    ///
    /// `device_identifier` stands in for the hardware serial in device facts on platforms that
    /// don't expose one to apps (`identifierForVendor` on iOS, `ANDROID_ID` on Android); pass the
    /// same value as at enrollment.
    #[uniffi::constructor]
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "ios")),
        expect(
            clippy::needless_pass_by_value,
            reason = "uniffi constructors take owned values"
        )
    )]
    pub fn new(
        keychain_group: Option<String>,
        device_identifier: Option<String>,
    ) -> Result<Arc<Self>, SysdError> {
        if device_identifier.is_some() {
            ak_platform_facts::hardware::set_static_serial(device_identifier);
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if let Some(group) = keychain_group {
            ak_platform_keyring::macos::set_access_group(group);
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        let _ = keychain_group;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| SysdError::Invalid(e.to_string()))?;
        Ok(Arc::new(Self {
            rt: Some(rt),
            started: AtomicBool::new(false),
            flows: Mutex::new(HashMap::new()),
        }))
    }

    /// The authentik instances this device is enrolled with, in enrollment order.
    pub async fn authentik_urls(&self) -> Result<Vec<String>, SysdError> {
        Ok(self
            .enrollments()
            .await?
            .into_iter()
            .map(|e| e.authentik_url)
            .collect())
    }

    /// Exchanges a one-time registration token for this device's token with `authentik_url` and
    /// persists it, replacing an existing enrollment with that instance, then checks in.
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
        let mut enrollments = self.enrollments().await?;
        // The same instance with or without a trailing slash.
        let key = authentik_url.trim_end_matches('/');
        enrollments.retain(|e| e.authentik_url.trim_end_matches('/') != key);
        enrollments.push(Enrollment {
            authentik_url: authentik_url.clone(),
            device_identifier,
            device_token: res.token,
        });
        self.save(&enrollments).await?;
        self.flows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&authentik_url);
        if let Err(e) = self.check_in(authentik_url).await {
            tracing::warn!("check-in after enrollment failed: {e}");
        }
        Ok(())
    }

    /// Forgets the enrollment with `authentik_url` on this device; authentik keeps the device
    /// until it's deleted there.
    pub async fn unenroll(&self, authentik_url: String) -> Result<(), SysdError> {
        let mut enrollments = self.enrollments().await?;
        let key = authentik_url.trim_end_matches('/');
        enrollments.retain(|e| e.authentik_url.trim_end_matches('/') != key);
        self.save(&enrollments).await?;
        self.flows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&authentik_url);
        Ok(())
    }

    /// The device facts a check-in sends, as pretty-printed JSON.
    pub async fn facts(&self) -> Result<String, SysdError> {
        let facts = tokio::task::spawn_blocking(ak_platform_facts::gather)
            .await
            .map_err(|e| SysdError::Invalid(e.to_string()))?;
        serde_json::to_string_pretty(&facts).map_err(|e| SysdError::Invalid(e.to_string()))
    }

    /// Sends device facts to the instance at `authentik_url` and returns the seconds until its
    /// next check-in is due.
    pub async fn check_in(&self, authentik_url: String) -> Result<u64, SysdError> {
        let e = self
            .enrollments()
            .await?
            .into_iter()
            .find(|e| e.authentik_url.trim_end_matches('/') == authentik_url.trim_end_matches('/'))
            .ok_or(SysdError::NotEnrolled)?;
        let cfg = device_api(&e)?;
        let remote = endpoints_agents_connectors_agent_config_retrieve(&cfg)
            .await
            .map_err(|e| SysdError::Http(e.to_string()))?;
        self.flows.lock().unwrap_or_else(|e| e.into_inner()).insert(
            e.authentik_url.clone(),
            (remote.endpoint_flows, Instant::now()),
        );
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

    /// Checks in with every instance now and then on the shortest interval they configure until
    /// this `Sysd` is dropped. Calling it again is a no-op. Mobile OSes suspend background apps,
    /// so the host should also call [`Self::check_in`] from its own background scheduler.
    pub fn start(self: Arc<Self>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(rt) = &self.rt else { return };
        let this = Arc::downgrade(&self);
        rt.spawn(async move {
            loop {
                let Some(sysd) = this.upgrade() else { return };
                let mut delay = DEFAULT_REFRESH_INTERVAL_SECS;
                for url in sysd.authentik_urls().await.unwrap_or_default() {
                    match sysd.check_in(url.clone()).await {
                        Ok(d) => delay = delay.min(d),
                        Err(e) => tracing::warn!("check-in with {url} failed: {e}"),
                    }
                }
                drop(sysd);
                let jitter = u64::try_from(uuid::Uuid::new_v4().as_u128() % 30).unwrap_or(0);
                tokio::time::sleep(Duration::from_secs(delay + jitter)).await;
            }
        });
    }

    /// Whether `url` is a flow with an endpoint stage on an instance this device is enrolled
    /// with, i.e. one the host should render itself and prove the device to.
    pub async fn is_endpoint_flow(&self, url: String) -> Result<bool, SysdError> {
        Ok(self.enrollment_for(&url).await?.is_some())
    }

    /// A fresh single-use JWT proving this device to the endpoint stage of the flow at `url`,
    /// signed for the instance that flow belongs to, see [`sign_endpoint_token`].
    pub async fn sign_endpoint_token(&self, url: String) -> Result<String, SysdError> {
        let e = self
            .enrollment_for(&url)
            .await?
            .ok_or(SysdError::NotEnrolled)?;
        sign_endpoint_token(&e.device_token, &e.device_identifier)
    }
}

impl Sysd {
    async fn enrollments(&self) -> Result<Vec<Enrollment>, SysdError> {
        let data = match ak_platform_keyring::store()
            .get(&keyring_service(), KEYRING_USER, Accessibility::User)
            .await
        {
            Ok(data) => data,
            Err(KeyringError::NotFound()) => return Ok(Vec::new()),
            Err(e) => return Err(SysdError::Keyring(e.to_string())),
        };
        match serde_json::from_str(&data).map_err(|e| SysdError::Invalid(e.to_string()))? {
            Stored::Many(enrollments) => Ok(enrollments),
            Stored::One(enrollment) => Ok(vec![enrollment]),
        }
    }

    async fn save(&self, enrollments: &[Enrollment]) -> Result<(), SysdError> {
        ak_platform_keyring::store()
            .set(
                &keyring_service(),
                KEYRING_USER,
                // Readable after first unlock: the SSO extension and check-ins run locked.
                Accessibility::User,
                serde_json::to_string(enrollments)
                    .map_err(|e| SysdError::Invalid(e.to_string()))?,
            )
            .await
            .map_err(|e| SysdError::Keyring(e.to_string()))
    }

    /// The enrollment whose instance serves `url` as an endpoint flow. Only instances on `url`'s
    /// origin are asked for their flows.
    async fn enrollment_for(&self, url: &str) -> Result<Option<Enrollment>, SysdError> {
        let enrollments = self.enrollments().await?;
        if enrollments.is_empty() {
            return Err(SysdError::NotEnrolled);
        }
        let origin = Url::parse(url)
            .map_err(|e| SysdError::Invalid(e.to_string()))?
            .origin();
        for e in enrollments {
            if Url::parse(&e.authentik_url).map(|u| u.origin()).ok() != Some(origin.clone()) {
                continue;
            }
            let cached = self
                .flows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&e.authentik_url)
                .filter(|(_, fetched)| fetched.elapsed() < FLOWS_TTL)
                .map(|(flows, _)| flows.clone());
            let flows = if let Some(flows) = cached {
                flows
            } else {
                let remote = endpoints_agents_connectors_agent_config_retrieve(&device_api(&e)?)
                    .await
                    .map_err(|e| SysdError::Http(e.to_string()))?;
                self.flows.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    e.authentik_url.clone(),
                    (remote.endpoint_flows.clone(), Instant::now()),
                );
                remote.endpoint_flows
            };
            if is_endpoint_flow(url, &e.authentik_url, &flows) {
                return Ok(Some(e));
            }
        }
        Ok(None)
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
    api_config(
        &e.authentik_url,
        &format!("Bearer+agent {}", e.device_token),
    )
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

    fn enrollment(url: &str, token: &str) -> Enrollment {
        Enrollment {
            authentik_url: url.to_owned(),
            device_identifier: "id-1".to_owned(),
            device_token: token.to_owned(),
        }
    }

    fn verifies(jwt: &str, device_token: &str) -> bool {
        let mut v = Validation::new(Algorithm::HS512);
        v.set_audience(&[ENDPOINT_AUDIENCE]);
        v.set_issuer(&["id-1"]);
        decode::<Value>(
            jwt,
            &DecodingKey::from_secret(device_token.as_bytes()).expect("key"),
            &v,
        )
        .is_ok()
    }

    /// One test for everything touching the keyring entry, which all tests in this process share.
    #[tokio::test]
    async fn signs_for_the_matching_instance() {
        let sysd = Sysd::new(None, None).expect("failed to build sysd");
        let flow = "https://a.example/if/flow/default-authentication-flow/".to_owned();
        sysd.save(&[]).await.expect("failed to clear enrollments");
        assert!(matches!(
            sysd.sign_endpoint_token(flow.clone()).await,
            Err(SysdError::NotEnrolled)
        ));

        // An enrollment stored before several instances were supported still reads.
        ak_platform_keyring::store()
            .set(
                &keyring_service(),
                KEYRING_USER,
                Accessibility::User,
                serde_json::to_string(&enrollment("https://a.example", "ta")).expect("serialize"),
            )
            .await
            .expect("failed to store enrollment");
        assert_eq!(
            sysd.authentik_urls().await.expect("failed to list"),
            vec!["https://a.example"]
        );

        let mut enrollments = sysd.enrollments().await.expect("failed to load");
        enrollments.push(enrollment("https://b.example/", "tb"));
        sysd.save(&enrollments).await.expect("failed to save");
        {
            let mut flows = sysd.flows.lock().expect("lock");
            let slugs = vec!["default-authentication-flow".to_owned()];
            flows.insert(
                "https://a.example".to_owned(),
                (slugs.clone(), Instant::now()),
            );
            flows.insert("https://b.example/".to_owned(), (slugs, Instant::now()));
        }
        let jwt = sysd
            .sign_endpoint_token(flow.clone())
            .await
            .expect("failed to sign for a");
        assert!(verifies(&jwt, "ta"));
        let jwt = sysd
            .sign_endpoint_token(
                "https://b.example/if/flow/default-authentication-flow/".to_owned(),
            )
            .await
            .expect("failed to sign for b");
        assert!(verifies(&jwt, "tb"));
        assert!(
            !sysd
                .is_endpoint_flow(
                    "https://c.example/if/flow/default-authentication-flow/".to_owned()
                )
                .await
                .expect("failed to check c")
        );

        sysd.unenroll("https://a.example/".to_owned())
            .await
            .expect("failed to unenroll");
        assert_eq!(
            sysd.authentik_urls().await.expect("failed to list"),
            vec!["https://b.example/"]
        );
        assert!(
            !sysd
                .is_endpoint_flow(flow)
                .await
                .expect("failed to check a")
        );
        sysd.save(&[]).await.expect("failed to clear enrollments");
    }
}
