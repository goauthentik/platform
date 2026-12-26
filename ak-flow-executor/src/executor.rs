use std::{collections::HashMap, fmt::Display, sync::Arc};

use ak_platform::http::client_builder;
use authentik_client::{
    apis::{
        Error,
        configuration::Configuration,
        flows_api::{
            FlowsExecutorGetError, FlowsExecutorSolveError, flows_executor_get,
            flows_executor_solve,
        },
    },
    models::{ChallengeTypes, ErrorDetail, FlowChallengeResponseRequest},
};
use cookie_store::Cookie;
use eyre::Report;
use reqwest::{
    Client,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};

use crate::{
    builder::FlowExecutorBuilder,
    solvers::{
        AuthenticatorValidateSolver, ConsentSolver, IdentificationSolver, PasswordSolver,
        UserLoginSolver,
    },
};

pub const HEADER_AUTHENTIK_REMOTE_IP: &str = "X-authentik-remote-ip";
pub const HEADER_AUTHENTIK_OUTPOST_TOKEN: &str = "X-authentik-outpost-token";
const HEADER_AUTHENTIK_CSRF: &str = "X-authentik-CSRF";
const CSRF_COOKIE: &str = "authentik_csrf";

#[derive(Debug)]
pub enum FlowError {
    FlowGet(Error<FlowsExecutorGetError>),
    FlowSolve(Error<FlowsExecutorSolveError>),
    Other(Report),
}

impl Display for FlowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FlowGet(error) => error.fmt(f),
            Self::FlowSolve(error) => error.fmt(f),
            Self::Other(report) => report.fmt(f),
        }
    }
}
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl std::error::Error for FlowError {}

pub trait Solver {
    fn component(&self) -> String;
    fn solve(
        &self,
        ct: ChallengeTypes,
        answers: HashMap<String, String>,
    ) -> Result<FlowChallengeResponseRequest, FlowError>;
}

pub struct FlowExecutor {
    flow_slug: String,
    api_config: Configuration,
    nc: Option<ChallengeTypes>,

    pub(crate) solvers: Vec<Box<dyn Solver + Send + Sync>>,
    pub(crate) answers: HashMap<String, String>,

    jar: Arc<CookieStoreMutex>,
}

impl FlowExecutor {
    pub fn builder() -> FlowExecutorBuilder {
        FlowExecutorBuilder::default()
    }

    pub(crate) fn new(
        flow_slug: String,
        ref_config: Configuration,
        mut headers: HeaderMap,
        jar: Option<Arc<CookieStoreMutex>>,
    ) -> Result<Self, FlowError> {
        let jar = jar.unwrap_or_else(|| Arc::new(CookieStoreMutex::new(CookieStore::new())));
        let mut cfg = Configuration::new();
        cfg.user_agent = Some(ak_meta::user_agent());
        cfg.base_path.clone_from(&ref_config.base_path);
        if let Some(at) = ref_config.bearer_access_token {
            headers.insert(
                HeaderName::from_static(HEADER_AUTHENTIK_OUTPOST_TOKEN),
                HeaderValue::from_str(&format!("Bearer {at}"))
                    .map_err(|e| FlowError::Other(eyre::eyre!(e)))?,
            );
        }
        let base_url =
            url::Url::parse(&cfg.base_path).map_err(|e| FlowError::Other(eyre::eyre!(e)))?;
        let csrf_jar = Arc::clone(&jar);
        cfg.client = reqwest_middleware::ClientBuilder::new(
            client_builder()
                // NOTE: only `cookie_provider` here — calling `cookie_store(true)`
                // afterwards would override this shared jar with a throwaway default
                // one (per reqwest docs), leaving `cookie_jar()` empty so the finish
                // redirect client can't reuse the authenticated session.
                .cookie_provider(Arc::clone(&jar))
                .default_headers(headers)
                .build()
                .map_err(|e| FlowError::Other(eyre::eyre!(e)))?,
        )
        // An authenticated session needs the CSRF token on writes, like a browser sends it.
        .with_init(move |req: reqwest_middleware::RequestBuilder| {
            let token = csrf_jar.lock().ok().and_then(|store| {
                store
                    .matches(&base_url)
                    .into_iter()
                    .find(|c| c.name() == CSRF_COOKIE)
                    .map(|c| c.value().to_owned())
            });
            match token {
                Some(token) => req.header(HEADER_AUTHENTIK_CSRF, token),
                None => req,
            }
        })
        .build();
        Ok(Self {
            flow_slug,
            api_config: cfg,
            nc: None,
            solvers: vec![
                Box::new(IdentificationSolver {}),
                Box::new(PasswordSolver {}),
                Box::new(UserLoginSolver {}),
                Box::new(AuthenticatorValidateSolver {}),
                Box::new(ConsentSolver {}),
            ],
            answers: HashMap::new(),
            jar,
        })
    }

    pub fn challenge(&self) -> Option<ChallengeTypes> {
        self.nc.clone()
    }

    pub fn cookie_jar(&self) -> Arc<CookieStoreMutex> {
        Arc::clone(&self.jar)
    }

    pub fn get_session(&self) -> Result<Cookie<'static>, FlowError> {
        let url = url::Url::parse(&self.api_config.base_path)
            .map_err(|e| FlowError::Other(eyre::eyre!(e)))?;
        let Some(domain) = url.domain() else {
            return Err(FlowError::Other(eyre::eyre!("Failed to get domain")));
        };
        let jar = Arc::clone(&self.jar);
        let binding = jar
            .lock()
            .map_err(|e| FlowError::Other(eyre::eyre!("Failed to lock cookies: {:?}", e)))?;
        let cookie = binding.get_any(domain, url.path(), "authentik_session");
        if let Some(c) = cookie {
            return Ok(c.clone());
        }
        Err(FlowError::Other(eyre::eyre!("No cookie found")))
    }

    pub fn get_client(&self) -> Client {
        self.api_config.client.as_ref().clone()
    }

    pub async fn start(&mut self) -> Result<(), FlowError> {
        let challenge = self.get_initial_challenge().await?;
        self.nc = Some(challenge);
        Ok(())
    }

    pub async fn execute(&mut self) -> Result<bool, FlowError> {
        tracing::trace!("Starting flow execution");
        self.start().await?;
        return self.solver(1).await;
    }

    async fn solver(&mut self, depth: i16) -> Result<bool, FlowError> {
        if depth >= 10 {
            return Err(FlowError::Other(eyre::eyre!(
                "exceeded stage recursion depth"
            )));
        }
        tracing::trace!(iteration = depth, "Solver iter");
        let done = self.solve_flow_challenge(None).await?;
        if done {
            return Ok(done);
        }
        return Box::pin(self.solver(depth + 1)).await;
    }

    pub async fn get_initial_challenge(&self) -> Result<ChallengeTypes, FlowError> {
        let challenge = flows_executor_get(&self.api_config, &self.flow_slug, "")
            .await
            .map_err(FlowError::FlowGet)?;
        tracing::trace!(component = challenge.component(), "Got initial challenge");
        Ok(challenge)
    }

    pub async fn solve_flow_challenge(
        &mut self,
        response: Option<FlowChallengeResponseRequest>,
    ) -> Result<bool, FlowError> {
        let Some(nc) = self.nc.clone() else {
            return Err(FlowError::Other(eyre::eyre!("no current stage")));
        };
        let mut res = response;
        if res.is_none() {
            if let Some(errors) = nc.response_errors() {
                for (key, errs) in errors {
                    if let Some(err) = errs.into_iter().next() {
                        return Err(FlowError::Other(eyre::eyre!(
                            "flow error {}: {}",
                            key,
                            err.string
                        )));
                    }
                }
            }
            match nc {
                ChallengeTypes::AkStageAccessDenied(_) => {
                    tracing::warn!("access denied");
                    return Ok(false);
                }
                ChallengeTypes::XakFlowRedirect(_) => {
                    tracing::info!("Flow finished");
                    return Ok(true);
                }
                ChallengeTypes::AkProviderOauth2DeviceCodeFinish(_) => {
                    tracing::info!("Flow finished");
                    return Ok(true);
                }
                _ => {
                    let component = nc.component();
                    tracing::trace!(component, "Finding solver for component");
                    for solver in &self.solvers {
                        if solver.component() != component {
                            continue;
                        }
                        tracing::trace!(component, "Found solver for component");
                        res = Some(solver.solve(nc.clone(), self.answers.clone())?);
                    }
                }
            }
        }
        tracing::trace!("Got response for challenge {:?}", res);

        let challenge = flows_executor_solve(&self.api_config, &self.flow_slug, "", res)
            .await
            .map_err(FlowError::FlowSolve)?;
        tracing::trace!(component = challenge.component(), "Got challenge");
        self.nc = Some(challenge);
        Ok(false)
    }
}

trait ChallengeCommon {
    fn component(&self) -> String;
    fn response_errors(&self) -> Option<HashMap<String, Vec<ErrorDetail>>>;
}

impl ChallengeCommon for ChallengeTypes {
    fn component(&self) -> String {
        match &self {
            Self::AkStageAccessDenied(_) => "ak-stage-access-denied".to_owned(),
            Self::AkSourceOauthApple(_) => "ak-source-oauth-apple".to_owned(),
            Self::AkStageAuthenticatorDuo(_) => "ak-stage-authenticator-duo".to_owned(),
            Self::AkStageAuthenticatorEmail(_) => "ak-stage-authenticator-email".to_owned(),
            Self::AkStageAuthenticatorSms(_) => "ak-stage-authenticator-sms".to_owned(),
            Self::AkStageAuthenticatorStatic(_) => "ak-stage-authenticator-static".to_owned(),
            Self::AkStageAuthenticatorTotp(_) => "ak-stage-authenticator-totp".to_owned(),
            Self::AkStageAuthenticatorValidate(_) => "ak-stage-authenticator-validate".to_owned(),
            Self::AkStageAuthenticatorWebauthn(_) => "ak-stage-authenticator-webauthn".to_owned(),
            Self::AkStageAutosubmit(_) => "ak-stage-autosubmit".to_owned(),
            Self::AkStageCaptcha(_) => "ak-stage-captcha".to_owned(),
            Self::AkStageConsent(_) => "ak-stage-consent".to_owned(),
            Self::AkStageDummy(_) => "ak-stage-dummy".to_owned(),
            Self::AkStageEmail(_) => "ak-stage-email".to_owned(),
            Self::AkStageEndpointAgent(_) => "ak-stage-endpoint-agent".to_owned(),
            Self::AkStageFlowError(_) => "ak-stage-flow-error".to_owned(),
            Self::XakFlowFrame(_) => "xak-flow-frame".to_owned(),
            Self::AkStageIdentification(_) => "ak-stage-identification".to_owned(),
            Self::AkProviderIframeLogout(_) => "ak-provider-iframe-logout".to_owned(),
            Self::AkProviderSamlNativeLogout(_) => "ak-provider-saml-native-logout".to_owned(),
            Self::AkProviderOauth2DeviceCode(_) => "ak-provider-oauth2-device-code".to_owned(),
            Self::AkProviderOauth2DeviceCodeFinish(_) => {
                "ak-provider-oauth2-device-code-finish".to_owned()
            }
            Self::AkStagePassword(_) => "ak-stage-password".to_owned(),
            Self::AkSourcePlex(_) => "ak-source-plex".to_owned(),
            Self::AkStagePrompt(_) => "ak-stage-prompt".to_owned(),
            Self::XakFlowRedirect(_) => "xak-flow-redirect".to_owned(),
            Self::AkStageSessionEnd(_) => "ak-stage-session-end".to_owned(),
            Self::XakFlowShell(_) => "xak-flow-shell".to_owned(),
            Self::AkSourceTelegram(_) => "ak-source-telegram".to_owned(),
            Self::AkStageUserLogin(_) => "ak-stage-user-login".to_owned(),
        }
    }

    fn response_errors(&self) -> Option<HashMap<String, Vec<ErrorDetail>>> {
        match self {
            Self::AkStageAccessDenied(access_denied_challenge) => {
                access_denied_challenge.response_errors.clone()
            }
            Self::AkSourceOauthApple(apple_login_challenge) => {
                apple_login_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorDuo(authenticator_duo_challenge) => {
                authenticator_duo_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorEmail(authenticator_email_challenge) => {
                authenticator_email_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorSms(authenticator_sms_challenge) => {
                authenticator_sms_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorStatic(authenticator_static_challenge) => {
                authenticator_static_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorTotp(authenticator_totp_challenge) => {
                authenticator_totp_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorValidate(authenticator_validation_challenge) => {
                authenticator_validation_challenge.response_errors.clone()
            }
            Self::AkStageAuthenticatorWebauthn(authenticator_web_authn_challenge) => {
                authenticator_web_authn_challenge.response_errors.clone()
            }
            Self::AkStageAutosubmit(autosubmit_challenge) => {
                autosubmit_challenge.response_errors.clone()
            }
            Self::AkStageCaptcha(captcha_challenge) => captcha_challenge.response_errors.clone(),
            Self::AkStageConsent(consent_challenge) => consent_challenge.response_errors.clone(),
            Self::AkStageDummy(dummy_challenge) => dummy_challenge.response_errors.clone(),
            Self::AkStageEmail(email_challenge) => email_challenge.response_errors.clone(),
            Self::AkStageEndpointAgent(endpoint_agent_challenge) => {
                endpoint_agent_challenge.response_errors.clone()
            }
            Self::AkStageFlowError(flow_error_challenge) => {
                flow_error_challenge.response_errors.clone()
            }
            Self::XakFlowFrame(frame_challenge) => frame_challenge.response_errors.clone(),
            Self::AkStageIdentification(identification_challenge) => {
                identification_challenge.response_errors.clone()
            }
            Self::AkProviderIframeLogout(iframe_logout_challenge) => {
                iframe_logout_challenge.response_errors.clone()
            }
            Self::AkProviderSamlNativeLogout(native_logout_challenge) => {
                native_logout_challenge.response_errors.clone()
            }
            Self::AkProviderOauth2DeviceCode(oauth_device_code_challenge) => {
                oauth_device_code_challenge.response_errors.clone()
            }
            Self::AkProviderOauth2DeviceCodeFinish(oauth_device_code_finish_challenge) => {
                oauth_device_code_finish_challenge.response_errors.clone()
            }
            Self::AkStagePassword(password_challenge) => password_challenge.response_errors.clone(),
            Self::AkSourcePlex(plex_authentication_challenge) => {
                plex_authentication_challenge.response_errors.clone()
            }
            Self::AkStagePrompt(prompt_challenge) => prompt_challenge.response_errors.clone(),
            Self::XakFlowRedirect(redirect_challenge) => redirect_challenge.response_errors.clone(),
            Self::AkStageSessionEnd(session_end_challenge) => {
                session_end_challenge.response_errors.clone()
            }
            Self::XakFlowShell(shell_challenge) => shell_challenge.response_errors.clone(),
            Self::AkSourceTelegram(telegram_login_challenge) => {
                telegram_login_challenge.response_errors.clone()
            }
            Self::AkStageUserLogin(user_login_challenge) => {
                user_login_challenge.response_errors.clone()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use httptest::{Expectation, Server, matchers::*, responders::*};

    use super::*;

    /// Regression test for the cookie-jar sharing bug: the flow executor's HTTP
    /// client must persist received cookies into the jar returned by
    /// `cookie_jar()`, so the interactive-auth finish client (which shares that
    /// jar) can reuse the authenticated session. Previously the client was built
    /// with both `.cookie_provider(jar)` and `.cookie_store(true)`; per reqwest's
    /// docs the latter overrode the shared jar with a throwaway one, leaving
    /// `cookie_jar()` empty and the finish request unauthenticated.
    #[tokio::test]
    async fn client_stores_cookies_in_shared_jar() {
        let server = Server::run();
        server.expect(
            Expectation::matching(request::method_path("GET", "/")).respond_with(
                status_code(200)
                    .append_header("Set-Cookie", "authentik_session=shared-jar-token; Path=/"),
            ),
        );

        let mut ref_config = Configuration::new();
        ref_config.base_path = server.url_str("/").trim_end_matches('/').to_string();
        let fex =
            FlowExecutor::new("test-flow".to_string(), ref_config, HeaderMap::new(), None).unwrap();

        // Drive one request through the executor's client so the Set-Cookie lands
        // in the jar.
        fex.get_client()
            .get(server.url_str("/"))
            .send()
            .await
            .unwrap();

        let jar = fex.cookie_jar();
        let store = jar.lock().unwrap();
        assert!(
            store.iter_any().any(|c| c.name() == "authentik_session"),
            "authentik_session cookie must be stored in the shared jar returned by cookie_jar()"
        );
    }
}
