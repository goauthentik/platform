use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use ak_meta::user_agent;
use ak_platform::{
    events::EventBus,
    http::{ReqwestResponseError as _, client_builder},
    shared::AuthentikClaims,
    storage::cfgmgr::ConfigManager,
};
use chrono::{TimeDelta, Utc};
use eyre::{Result, WrapErr as _};
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use tokio::sync::{Notify, RwLock};

use crate::{config::ConfigV1, token::Token};

/// Deep link that opens the desktop app's profile page, where the user can sign in again.
pub const REAUTH_URL: &str = "io.goauthentik.platform://open?page=profiles";

#[derive(Debug)]
struct ReauthRequired(String);

impl std::fmt::Display for ReauthRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "session for profile '{}' expired, sign in again: {REAUTH_URL}",
            self.0
        )
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl std::error::Error for ReauthRequired {}

/// Dispatched once when a profile's refresh token is rejected, so the user can be asked to sign
/// in again (see [`REAUTH_URL`]).
#[derive(Clone, Debug)]
pub struct ProfileReauthRequired {
    pub profile: String,
}

impl ProfileReauthRequired {
    pub fn notification(&self) -> (&'static str, String) {
        (
            "Sign in again",
            format!(
                "The session for profile '{}' expired. Open the authentik Agent to sign in again.",
                self.profile
            ),
        )
    }
}

/// Outcome of the most recent failed renewal.
#[derive(Clone, Debug)]
pub struct RenewFailure {
    pub error: String,
    /// The server rejected the refresh token (e.g. it expired while the
    /// machine was offline); only signing in again fixes this.
    pub reauth: bool,
    /// Refresh token the failure applies to, so it clears once the profile
    /// is set up again with a new one.
    refresh_token: String,
}

/// Time between renewal attempts once the access token has expired.
const RENEW_RETRY_INTERVAL: Duration = Duration::from_secs(30);

/// Minimum time between two fetches of a key set that's missing a token's key.
const JWKS_REFETCH_INTERVAL: Duration = Duration::from_secs(60);

/// A profile's JWKS, fetched on first use rather than at startup, so an unreachable
/// instance doesn't fail the profile, and fetched again when a token is signed with a
/// key it doesn't have, as happens after a key rotation.
struct Jwks {
    url: String,
    cached: RwLock<Option<(Arc<JwkSet>, Instant)>>,
}

impl Jwks {
    /// Returns the key set to verify `token` with.
    async fn for_token(&self, token: &str) -> Result<Arc<JwkSet>> {
        let kid = decode_header(token)?.kid.unwrap_or_default();
        if let Some((set, fetched)) = &*self.cached.read().await
            && (set.find(&kid).is_some() || fetched.elapsed() < JWKS_REFETCH_INTERVAL)
        {
            return Ok(Arc::clone(set));
        }
        let set: Arc<JwkSet> = Arc::new(
            client_builder()
                .build()?
                .get(&self.url)
                .header(reqwest::header::USER_AGENT, user_agent())
                .send()
                .await?
                .error_with_response()
                .await?
                .json()
                .await?,
        );
        *self.cached.write().await = Some((Arc::clone(&set), Instant::now()));
        Ok(set)
    }
}

pub struct ProfileTokenManager {
    profile_name: String,
    cfg: Arc<ConfigManager<ConfigV1>>,
    jwks: Option<Arc<Jwks>>,
    cancel: Arc<Notify>,
    failed: Arc<RwLock<Option<RenewFailure>>>,
    bus: EventBus,
}

impl ProfileTokenManager {
    pub async fn new_verified<N: Into<String>>(
        profile_name: N,
        cfg: Arc<ConfigManager<ConfigV1>>,
        bus: EventBus,
    ) -> Result<Self> {
        let profile_name = profile_name.into();
        let jwks_url = {
            let config = cfg.read().await;
            let profile = config
                .profiles
                .get(&profile_name)
                .ok_or_else(|| eyre::eyre!("profile not found"))?;
            config
                .settings
                .effective()
                .profile_management
                .check_dpop(profile.dpop_enabled())?;
            format!(
                "{}/application/o/{}/jwks/",
                profile.authentik_url, profile.app_slug
            )
        };

        let jwks = Arc::new(Jwks {
            url: jwks_url,
            cached: RwLock::new(None),
        });
        let cancel = Arc::new(Notify::new());
        let failed = Arc::new(RwLock::new(None));

        // start_renewing needs owned data since the task must be 'static
        let cancel_bg = Arc::clone(&cancel);
        let cfg_bg = Arc::clone(&cfg);
        let name_bg = profile_name.clone();
        let failed_bg = Arc::clone(&failed);
        let bus_bg = bus.clone();
        tokio::spawn(async move {
            Self::start_renewing(name_bg, cfg_bg, cancel_bg, failed_bg, bus_bg).await;
        });

        Ok(Self {
            profile_name,
            cfg,
            jwks: Some(jwks),
            cancel,
            failed,
            bus,
        })
    }

    pub fn new<N: Into<String>>(
        profile_name: N,
        cfg: Arc<ConfigManager<ConfigV1>>,
        bus: EventBus,
    ) -> Self {
        Self {
            profile_name: profile_name.into(),
            cfg,
            jwks: None,
            cancel: Arc::new(Notify::new()),
            failed: Arc::new(RwLock::new(None)),
            bus,
        }
    }

    /// Returns the most recent failed renewal, unless the profile's refresh
    /// token has been replaced since.
    pub async fn failure(&self) -> Option<RenewFailure> {
        let current = self.current_refresh_token().await.ok()?;
        self.failed
            .read()
            .await
            .clone()
            .filter(|f| f.refresh_token == current)
    }

    async fn current_refresh_token(&self) -> Result<String> {
        let config = self.cfg.read().await;
        let profile = config
            .profiles
            .get(&self.profile_name)
            .ok_or_else(|| eyre::eyre!("profile not found"))?;
        Ok(profile.refresh_token())
    }

    pub async fn unverified(&self) -> Result<Token> {
        let raw = {
            let config = self.cfg.read().await;
            let profile = config
                .profiles
                .get(&self.profile_name)
                .ok_or_else(|| eyre::eyre!("profile not found"))?;
            profile.access_token()
        };
        Ok(Token {
            access_token: raw,
            token_type: None,
            refresh_token: None,
            expires_in: None,
        })
    }

    pub async fn token(&self) -> Result<Token> {
        let (raw, refresh) = {
            let config = self.cfg.read().await;
            let profile = config
                .profiles
                .get(&self.profile_name)
                .ok_or_else(|| eyre::eyre!("profile not found"))?;
            (profile.access_token(), profile.refresh_token())
        };

        if let Some(jwks) = &self.jwks {
            let verified = match jwks.for_token(&raw).await {
                Ok(set) => Self::verify_token(&raw, &set).map_err(eyre::Report::from),
                Err(e) => Err(e.wrap_err("failed to fetch JWKS")),
            };
            match verified {
                Ok(_) => {}
                Err(e)
                    if e.downcast_ref::<jsonwebtoken::errors::Error>()
                        .is_some_and(Self::is_expired) =>
                {
                    tracing::debug!("token expired, renewing");
                    self.renew().await?;
                    let config = self.cfg.read().await;
                    let profile = config
                        .profiles
                        .get(&self.profile_name)
                        .ok_or_else(|| eyre::eyre!("profile not found"))?;
                    return Ok(Token {
                        access_token: profile.access_token(),
                        token_type: None,
                        refresh_token: Some(profile.refresh_token()),
                        expires_in: None,
                    });
                }
                Err(e) => {
                    tracing::warn!("token verification failed, returning unverified: {e:?}");
                }
            }
        }

        Ok(Token {
            access_token: raw,
            token_type: None,
            refresh_token: Some(refresh),
            expires_in: None,
        })
    }

    pub fn stop(&self) {
        self.cancel.notify_waiters();
    }

    // start_renewing takes owned args rather than &self because the spawned
    // task must be 'static — the same reason Go uses a goroutine with a pointer.
    async fn start_renewing(
        profile_name: String,
        cfg: Arc<ConfigManager<ConfigV1>>,
        cancel: Arc<Notify>,
        failed: Arc<RwLock<Option<RenewFailure>>>,
        bus: EventBus,
    ) {
        loop {
            let sleep_dur = {
                let config = cfg.read().await;
                match config.profiles.get(&profile_name) {
                    None => {
                        tracing::warn!(
                            profile = profile_name,
                            "profile not found, stopping renewal"
                        );
                        return;
                    }
                    Some(profile) => Self::renew_delay(
                        Self::time_until_expiry(&profile.access_token()),
                        failed.read().await.is_some(),
                    ),
                }
            };

            tracing::debug!(
                profile = profile_name,
                "profile: renewing token in {sleep_dur:?}"
            );

            tokio::select! {
                () = tokio::time::sleep(sleep_dur) => {
                    tracing::debug!(profile = profile_name, "renewing token now");
                    // Construct a temporary manager view to reuse renew()
                    let ptm = Self {
                        profile_name: profile_name.clone(),
                        cfg: Arc::clone(&cfg),
                        jwks: None,
                        cancel: Arc::clone(&cancel),
                        failed: Arc::clone(&failed),
                        bus: bus.clone(),
                    };
                    if let Err(e) = ptm.renew().await {
                        tracing::warn!(profile = profile_name, "failed to renew token: {e:?}");
                    }
                }
                () = cancel.notified() => return,
            }
        }
    }

    /// Attempts a renewal and records the outcome so it can be queried via
    /// `failure()`, without requiring callers to drive the background
    /// renewal loop.
    async fn renew(&self) -> Result<()> {
        let refresh_token = self.current_refresh_token().await?;
        // A rejected refresh token stays rejected; don't keep sending it.
        if let Some(f) = self.failure().await
            && f.reauth
        {
            eyre::bail!(f.error);
        }
        let result = self.try_renew().await;
        let failure = result.as_ref().err().map(|e| RenewFailure {
            error: e.to_string(),
            reauth: e.downcast_ref::<ReauthRequired>().is_some(),
            refresh_token,
        });
        // The early return above keeps this to once per refresh token.
        if failure.as_ref().is_some_and(|f| f.reauth) {
            self.bus.dispatch(ProfileReauthRequired {
                profile: self.profile_name.clone(),
            });
        }
        *self.failed.write().await = failure;
        result
    }

    async fn try_renew(&self) -> Result<()> {
        let (token_url, refresh_token, client_id, dpop_signer) = {
            let config = self.cfg.read().await;
            let profile = config
                .profiles
                .get(&self.profile_name)
                .ok_or_else(|| eyre::eyre!("profile not found"))?;
            (
                format!("{}/application/o/token/", profile.authentik_url),
                profile.refresh_token(),
                profile.client_id.clone(),
                profile.dpop_signer(&self.profile_name)?,
            )
        };

        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "refresh_token")
            .append_pair("refresh_token", &refresh_token)
            .finish();
        let client = client_builder().build()?;
        let mut req = client
            .post(&token_url)
            .basic_auth(&client_id, None::<&str>)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .header(reqwest::header::USER_AGENT, user_agent());

        if let Some(signer) = &dpop_signer {
            let proof = crate::dpop::build_proof(signer.as_ref(), "POST", &token_url, None)?;
            req = req.header("DPoP", proof);
        }

        let res = req.body(body).send().await?;
        if res.status() == reqwest::StatusCode::BAD_REQUEST {
            let body = res.text().await?;
            // RFC 6749 5.2: an expired or revoked refresh token is `invalid_grant`.
            if serde_json::from_str::<serde_json::Value>(&body)
                .is_ok_and(|v| v.get("error").is_some_and(|e| e == "invalid_grant"))
            {
                return Err(ReauthRequired(self.profile_name.clone()).into());
            }
            eyre::bail!("token renewal failed: 400 {body}");
        }
        let new_token: Token = res
            .error_with_response()
            .await
            .wrap_err("token renewal failed")?
            .json()
            .await?;

        {
            let mut config = self.cfg.write().await;
            let profile = config
                .profiles
                .get_mut(&self.profile_name)
                .ok_or_else(|| eyre::eyre!("profile not found"))?;
            profile.set_access_token(&new_token.access_token);
            if let Some(rt) = &new_token.refresh_token
                && !rt.is_empty()
            {
                profile.set_refresh_token(rt);
            }
        }

        self.cfg.save().await?;
        tracing::debug!(profile = self.profile_name, "successfully refreshed token",);
        Ok(())
    }

    fn verify_token(
        token: &str,
        jwks: &JwkSet,
    ) -> std::result::Result<AuthentikClaims, jsonwebtoken::errors::Error> {
        let header = decode_header(token)?;
        let kid = header.kid.ok_or_else(|| {
            jsonwebtoken::errors::Error::from(
                jsonwebtoken::errors::ErrorKind::MissingRequiredClaim("kid".into()),
            )
        })?;
        let jwk = jwks.find(&kid).ok_or_else(|| {
            jsonwebtoken::errors::Error::from(jsonwebtoken::errors::ErrorKind::InvalidToken)
        })?;
        let key = DecodingKey::from_jwk(jwk)?;
        let mut validation = Validation::new(header.alg);
        validation.validate_exp = true;
        validation.validate_aud = false;
        let data = decode::<AuthentikClaims>(token, &key, &validation)?;
        Ok(data.claims)
    }

    fn time_until_expiry(token: &str) -> TimeDelta {
        let Ok(claims) = super::parse_unverified(token) else {
            return TimeDelta::seconds(60);
        };
        claims.exp - Utc::now()
    }

    /// How long to wait before the next renewal. An already expired token (e.g. after the
    /// machine was asleep) is renewed right away, unless the last attempt failed, then it's
    /// retried every [`RENEW_RETRY_INTERVAL`].
    fn renew_delay(until_expiry: TimeDelta, last_failed: bool) -> Duration {
        match until_expiry.to_std() {
            Ok(d) => d,
            Err(_) if last_failed => RENEW_RETRY_INTERVAL,
            Err(_) => Duration::ZERO,
        }
    }

    fn is_expired(e: &jsonwebtoken::errors::Error) -> bool {
        matches!(e.kind(), jsonwebtoken::errors::ErrorKind::ExpiredSignature)
    }
}

#[cfg(test)]
mod tests {
    use ak_platform::storage::cfgmgr::testutils::test_config_manager;

    use super::*;
    use crate::config::ConfigV1Profile;

    #[tokio::test]
    async fn jwks_refetched_for_unknown_key() {
        let url =
            crate::token::testutils::spawn_http_once("HTTP/1.1 200 OK", r#"{"keys":[]}"#).await;
        let jwks = Jwks {
            url,
            cached: RwLock::new(None),
        };
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        header.kid = Some("rotated".to_string());
        let token = jsonwebtoken::encode(
            &header,
            &serde_json::json!({}),
            &jsonwebtoken::EncodingKey::from_secret(b"test").unwrap(),
        )
        .unwrap();

        assert!(jwks.for_token(&token).await.is_ok());
        // The mock server only answers once, so this is served from the cache.
        assert!(jwks.for_token(&token).await.is_ok());
        // Once the cache is old enough, the missing key triggers a new fetch.
        if let Some((_, fetched)) = jwks.cached.write().await.as_mut() {
            *fetched -= JWKS_REFETCH_INTERVAL;
        }
        assert!(jwks.for_token(&token).await.is_err());
    }

    #[test]
    fn renew_delay_handles_expired_token() {
        assert_eq!(
            ProfileTokenManager::renew_delay(TimeDelta::seconds(10), false),
            Duration::from_secs(10)
        );
        // Expired while asleep: renew right away instead of failing the conversion.
        assert_eq!(
            ProfileTokenManager::renew_delay(TimeDelta::seconds(-282_463), false),
            Duration::ZERO
        );
        // Still expired after a failed renewal: back off rather than spin.
        assert_eq!(
            ProfileTokenManager::renew_delay(TimeDelta::seconds(-282_463), true),
            RENEW_RETRY_INTERVAL
        );
    }

    #[tokio::test]
    async fn renew_failure_is_recorded() {
        let cfg = test_config_manager::<ConfigV1>();
        cfg.write().await.profiles.insert(
            "p1".to_string(),
            ConfigV1Profile::from_tokens(
                // Nothing listens on port 1 on loopback, so this fails
                // immediately with ConnectionRefused rather than timing out.
                "http://127.0.0.1:1".to_string(),
                "app".to_string(),
                "client".to_string(),
                "access".to_string(),
                "refresh".to_string(),
            ),
        );

        let ptm = ProfileTokenManager::new("p1", cfg, EventBus::new());

        assert!(ptm.failure().await.is_none());
        assert!(ptm.renew().await.is_err());
        assert!(!ptm.failure().await.unwrap().reauth);
    }

    #[tokio::test]
    async fn rejected_refresh_token_requires_reauth() {
        let url = crate::token::testutils::spawn_http_once(
            "HTTP/1.1 400 Bad Request",
            r#"{"error":"invalid_grant"}"#,
        )
        .await;
        let cfg = test_config_manager::<ConfigV1>();
        let profile = |rt: &str| {
            ConfigV1Profile::from_tokens(
                url.clone(),
                "app".to_string(),
                "client".to_string(),
                "access".to_string(),
                rt.to_string(),
            )
        };
        cfg.write()
            .await
            .profiles
            .insert("p1".to_string(), profile("refresh"));
        let bus = EventBus::new();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        bus.on(move |e: ProfileReauthRequired| {
            let _ = tx.send(e.profile);
            async {}
        });
        let ptm = ProfileTokenManager::new("p1", Arc::clone(&cfg), bus);

        assert!(ptm.renew().await.is_err());
        assert!(ptm.failure().await.unwrap().reauth);
        assert_eq!(rx.recv().await.unwrap(), "p1");
        // The mock server only answers once: a second request would fail
        // without reauth, so this proves the dead token isn't resent.
        assert!(ptm.renew().await.is_err());
        assert!(ptm.failure().await.unwrap().reauth);
        tokio::task::yield_now().await;
        assert!(rx.try_recv().is_err(), "reauth is only announced once");

        // Signing in again replaces the refresh token and clears the state.
        cfg.write()
            .await
            .profiles
            .insert("p1".to_string(), profile("new-refresh"));
        assert!(ptm.failure().await.is_none());
    }
}
