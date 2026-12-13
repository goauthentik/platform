//! Endpoint-device logic shared by ak-sysd and the Apple SSO extensions (via uniffi).
//!
//! The extensions render flows with an endpoint stage in a web view and prove the device to the
//! stage with a short-lived JWT signed by the device token, see [`sign_endpoint_token`].

use std::time::{SystemTime, UNIX_EPOCH};

use authentik_client::{
    apis::{
        configuration::Configuration,
        endpoints_api::{
            endpoints_agents_connectors_agent_config_retrieve,
            endpoints_agents_connectors_enroll_create,
        },
    }, models::{DeviceFactsRequest, EnrollRequest},
};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use url::Url;

uniffi::setup_scaffolding!();

/// Audience the endpoint stage expects on device-signed tokens.
pub const ENDPOINT_AUDIENCE: &str = "goauthentik.io/platform/endpoint";
/// Lifetime of a device-signed token; the stage rejects longer ones.
const TOKEN_LIFETIME_SECS: u64 = 300;

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum EndpointError {
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("request failed: {0}")]
    Http(String),
}

/// Hex SHA-256 of the device token (the `X-Authentik-Platform-Auth-DTH` header).
pub fn device_token_hash(device_token: &str) -> String {
    hex::encode(Sha256::digest(device_token.as_bytes()))
}

/// Whether `url` is `/if/flow/<slug>/` on `authentik_url` for one of `flows`.
#[uniffi::export]
#[expect(clippy::needless_pass_by_value, reason = "uniffi can't pass slices")]
pub fn is_endpoint_flow(url: &str, authentik_url: &str, flows: Vec<String>) -> bool {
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
#[uniffi::export]
pub fn sign_endpoint_token(
    device_token: &str,
    device_identifier: &str,
) -> Result<String, EndpointError> {
    let iat = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| EndpointError::Invalid(e.to_string()))?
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
            .map_err(|e| EndpointError::Invalid(e.to_string()))?,
    )
    .map_err(|e| EndpointError::Invalid(e.to_string()))
}

fn api_config(authentik_url: &str, authorization: &str) -> Result<Configuration, EndpointError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(authorization).map_err(|e| EndpointError::Invalid(e.to_string()))?,
    );
    let client = reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .map_err(|e| EndpointError::Http(e.to_string()))?;
    Ok(Configuration {
        base_path: format!("{}/api/v3", authentik_url.trim_end_matches('/')),
        client: reqwest_middleware::ClientBuilder::new(client).build(),
        ..Default::default()
    })
}

/// Exchanges a one-time registration token for this device's permanent device token.
#[uniffi::export(async_runtime = "tokio")]
pub async fn enroll(
    authentik_url: String,
    registration_token: String,
    device_identifier: String,
    device_name: String,
) -> Result<String, EndpointError> {
    let cfg = api_config(&authentik_url, &format!("Bearer {registration_token}"))?;
    let res = endpoints_agents_connectors_enroll_create(
        &cfg,
        EnrollRequest::new(device_identifier, device_name),
    )
    .await
    .map_err(|e| EndpointError::Http(e.to_string()))?;
    Ok(res.token)
}

/// Slugs of the flows with an endpoint stage for this device's connector.
#[uniffi::export(async_runtime = "tokio")]
pub async fn endpoint_flows(
    authentik_url: String,
    device_token: String,
) -> Result<Vec<String>, EndpointError> {
    let cfg = api_config(&authentik_url, &format!("Bearer+agent {device_token}"))?;
    let remote = endpoints_agents_connectors_agent_config_retrieve(&cfg)
        .await
        .map_err(|e| EndpointError::Http(e.to_string()))?;
    Ok(remote.endpoint_flows)
}

#[uniffi::export(async_runtime = "tokio")]
pub async fn check_in() -> Result<String, EndpointError> {
    let facts = ak_platform_facts::gather();
    serde_json::to_string(&facts).map_err(|e| EndpointError::Invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use jsonwebtoken::{DecodingKey, Validation, decode};
    use serde_json::Value;

    use super::*;

    #[test]
    fn endpoint_flow_matching() {
        let flows = vec!["default-authentication-flow".to_owned()];
        let m = |url: &str, base: &str| is_endpoint_flow(url, base, flows.clone());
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
}
