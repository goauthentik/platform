//! The token exchange that turns a sign-in into tokens of the CLI provider
//! (`goauthentik.io/oauth/token-type/agent_device_auth`, authentik 2027.2+).

use ak_meta::user_agent;
use ak_platform::http::{client_builder, error_message};
use eyre::{Result, eyre};
use serde::Deserialize;

const GRANT_TYPE_TOKEN_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const TOKEN_TYPE_AGENT_DEVICE_AUTH: &str = "goauthentik.io/oauth/token-type/agent_device_auth";
const TOKEN_TYPE_AGENT_DEVICE_TOKEN: &str = "goauthentik.io/oauth/token-type/agent_device_token";

pub(crate) struct ExchangeRequest<'a> {
    pub(crate) authentik_url: &'a str,
    pub(crate) client_id: &'a str,
    pub(crate) scope: &'a str,
    /// The sign-in's device authentication token.
    pub(crate) subject_token: &'a str,
    /// This device's token, proving the exchange comes from the device it was issued to.
    pub(crate) device_token: &'a str,
    /// The caller's `DPoP` proof, forwarded as is.
    pub(crate) dpop_proof: &'a str,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ExchangeResponse {
    pub(crate) access_token: String,
    #[serde(default)]
    pub(crate) refresh_token: Option<String>,
    #[serde(default)]
    pub(crate) scope: Option<String>,
}

/// Why the server refused an exchange: the OAuth error code, which says whether trying
/// again can help (only for errors that aren't `invalid_grant`/`invalid_request`).
#[derive(Debug)]
pub(crate) struct ExchangeRefused {
    pub(crate) error: String,
    pub(crate) message: String,
}

impl std::fmt::Display for ExchangeRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "token exchange refused ({}): {}",
            self.error, self.message
        )
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl std::error::Error for ExchangeRefused {}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

pub(crate) fn token_url(authentik_url: &str) -> String {
    format!(
        "{}/application/o/token/",
        authentik_url.trim_end_matches('/')
    )
}

pub(crate) fn form(req: &ExchangeRequest<'_>) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", GRANT_TYPE_TOKEN_EXCHANGE)
        .append_pair("subject_token", req.subject_token)
        .append_pair("subject_token_type", TOKEN_TYPE_AGENT_DEVICE_AUTH)
        .append_pair("actor_token", req.device_token)
        .append_pair("actor_token_type", TOKEN_TYPE_AGENT_DEVICE_TOKEN)
        .append_pair("scope", req.scope)
        .finish()
}

pub(crate) async fn exchange(req: &ExchangeRequest<'_>) -> Result<ExchangeResponse> {
    let client = client_builder().build()?;
    let mut http = client
        .post(token_url(req.authentik_url))
        .basic_auth(req.client_id, None::<&str>)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .header(reqwest::header::USER_AGENT, user_agent());
    if !req.dpop_proof.is_empty() {
        http = http.header("DPoP", req.dpop_proof);
    }
    let res = http.body(form(req)).send().await?;
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.text().await?;
    if status.is_success() {
        return serde_json::from_str(&body).map_err(|e| eyre!("invalid token response: {e}"));
    }
    let error =
        serde_json::from_str::<ErrorBody>(&body).map_or_else(|_| status.to_string(), |b| b.error);
    Err(ExchangeRefused {
        error,
        message: error_message(&headers, &body),
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_form() {
        let req = ExchangeRequest {
            authentik_url: "https://ak.example/",
            client_id: "authentik-cli",
            scope: "openid offline_access",
            subject_token: "sub.jwt",
            device_token: "dt",
            dpop_proof: "",
        };
        assert_eq!(
            token_url(req.authentik_url),
            "https://ak.example/application/o/token/"
        );
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(form(&req).as_bytes())
            .into_owned()
            .collect();
        assert!(pairs.contains(&("subject_token".into(), "sub.jwt".into())));
        assert!(pairs.contains(&(
            "actor_token_type".into(),
            TOKEN_TYPE_AGENT_DEVICE_TOKEN.into()
        )));
        assert!(pairs.contains(&("scope".into(), "openid offline_access".into())));
        assert!(!pairs.iter().any(|(k, _)| k == "client_id"));
    }
}
