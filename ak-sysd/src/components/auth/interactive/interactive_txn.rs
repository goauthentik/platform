use std::sync::Arc;

use ak_flow_executor::executor::FlowExecutor;
use ak_platform::generated::sys_auth::{
    InteractiveAuthResult, InteractiveChallenge, TokenAuthRequest,
    interactive_challenge::PromptMeta, system_auth_token_server::SystemAuthToken as _,
};
use authentik_client::{
    apis::endpoints_api::endpoints_agents_connectors_auth_ia_create,
    models::{
        ChallengeTypes, DeviceClassesEnum, FlowChallengeResponseRequest,
        IdentificationChallengeResponseRequest, PasswordChallengeResponseRequest,
    },
};
use hex::encode as hex_encode;
use sha2::{Digest as _, Sha256};
use tonic::{Request, Status};

use super::{fido, redirect_scheme};
use crate::{
    cfg::domain::LoadedDomain,
    components::{SysdContext, auth::AuthComponent},
    util::to_status,
};

const QS_TOKEN: &str = "ak-auth-ia-token";
const PASSWORD_PROMPT: &str = "authentik Password: ";

// Value of the X-Authentik-Platform-Auth-DTH header.
pub(super) fn device_token_hash(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex_encode(hasher.finalize())
}

pub(crate) struct InteractiveAuthTransaction {
    pub id: String,
    pub result: Option<InteractiveAuthResult>,
    pub session_id: Option<String>,
    pub created_at: tokio::time::Instant,
    ctx: SysdContext,
    domain: Arc<LoadedDomain>,
    fex: FlowExecutor,
    username: String,
}

impl InteractiveAuthTransaction {
    pub(crate) async fn new(
        id: String,
        ctx: SysdContext,
        domain: Arc<LoadedDomain>,
        flow_slug: String,
        username: String,
    ) -> Result<Self, Status> {
        let mut fex = FlowExecutor::builder()
            .flow(flow_slug)
            .reference_config(domain.api.clone())
            .build()
            .await
            .map_err(|e| Status::internal(format!("failed to build flow executor: {e}")))?;
        fex.start()
            .await
            .map_err(|e| Status::internal(format!("failed to start flow: {e}")))?;
        Ok(Self {
            id,
            result: None,
            session_id: None,
            created_at: tokio::time::Instant::now(),
            ctx,
            domain,
            fex,
            username,
        })
    }

    /// Advances the flow, auto-solving identification/password where possible,
    /// until it produces a challenge for the client (or finishes).
    pub(crate) async fn get_next_challenge(&mut self) -> Result<InteractiveChallenge, Status> {
        let Some(ch) = self.fex.challenge() else {
            return Err(Status::internal("no current flow challenge"));
        };
        tracing::debug!(challenge = ?ch, "get_next_challenge");
        match ch {
            ChallengeTypes::XakFlowRedirect(_) => self.finish_success().await,
            ChallengeTypes::AkStageAccessDenied(c) => {
                self.result = Some(InteractiveAuthResult::PamPermDenied);
                Ok(InteractiveChallenge {
                    txid: self.id.clone(),
                    finished: true,
                    result: i32::from(InteractiveAuthResult::PamPermDenied),
                    prompt: c.error_message.unwrap_or_default(),
                    prompt_meta: i32::from(PromptMeta::PamErrorMsg),
                    component: "ak-stage-access-denied".to_owned(),
                    ..Default::default()
                })
            }
            ChallengeTypes::AkStageIdentification(c) => {
                if !c.password_fields {
                    let username = self.username.clone();
                    if let Some(err) = self.solve_challenge(username).await? {
                        return Ok(err);
                    }
                    return Box::pin(self.get_next_challenge()).await;
                }
                // Combined password field: Go returns a bare challenge here.
                Ok(InteractiveChallenge {
                    txid: self.id.clone(),
                    ..Default::default()
                })
            }
            ChallengeTypes::AkStagePassword(_) => Ok(InteractiveChallenge {
                txid: self.id.clone(),
                prompt: PASSWORD_PROMPT.to_owned(),
                prompt_meta: i32::from(PromptMeta::PamPromptEchoOff),
                component: "ak-stage-password".to_owned(),
                ..Default::default()
            }),
            ChallengeTypes::AkStageAuthenticatorValidate(c) => {
                let dc = c
                    .device_challenges
                    .iter()
                    .find(|d| d.device_class == DeviceClassesEnum::Webauthn)
                    .ok_or_else(|| Status::internal("no webauthn device challenge available"))?;
                fido::parse_webauthn_request(&self.id, dc, &self.domain.cfg.authentik_url)
            }
            _ => {
                tracing::warn!("unsupported interactive auth stage");
                Ok(InteractiveChallenge {
                    txid: self.id.clone(),
                    ..Default::default()
                })
            }
        }
    }

    /// Submits `value` for the current stage. `Ok(None)` on success;
    /// `Ok(Some(challenge))` carries a flow error back as an error prompt.
    pub(super) async fn solve_challenge(
        &mut self,
        value: String,
    ) -> Result<Option<InteractiveChallenge>, Status> {
        let Some(ch) = self.fex.challenge() else {
            return Err(Status::internal("no current flow challenge"));
        };
        tracing::debug!(challenge = ?ch, "solve_challenge");
        let req = match &ch {
            ChallengeTypes::AkStageIdentification(_) => {
                FlowChallengeResponseRequest::AkStageIdentification(
                    IdentificationChallengeResponseRequest {
                        uid_field: Some(Some(value)),
                        ..IdentificationChallengeResponseRequest::new()
                    },
                )
            }
            ChallengeTypes::AkStagePassword(_) => FlowChallengeResponseRequest::AkStagePassword(
                PasswordChallengeResponseRequest::new(value),
            ),
            ChallengeTypes::AkStageAuthenticatorValidate(c) => {
                let dc = c
                    .device_challenges
                    .iter()
                    .find(|d| d.device_class == DeviceClassesEnum::Webauthn)
                    .ok_or_else(|| Status::internal("no webauthn device challenge available"))?;
                fido::parse_webauthn_response(&value, dc, &self.domain.cfg.authentik_url)?
            }
            _ => return Err(Status::internal("cannot solve unsupported flow stage")),
        };
        match self.fex.solve_flow_challenge(Some(req)).await {
            Ok(_) => Ok(None),
            Err(e) => Ok(Some(InteractiveChallenge {
                txid: self.id.clone(),
                prompt: e.to_string(),
                prompt_meta: i32::from(PromptMeta::PamErrorMsg),
                ..Default::default()
            })),
        }
    }

    /// Exchanges the authenticated flow session for a one-time token via the
    /// finish redirect, then mints a real session from it.
    async fn finish_success(&mut self) -> Result<InteractiveChallenge, Status> {
        let ia = endpoints_agents_connectors_auth_ia_create(&self.domain.api, None)
            .await
            .map_err(|e| Status::internal(format!("failed to start interactive auth: {e}")))?;

        let dth = device_token_hash(&self.domain.cfg.token);
        let (client, captured) =
            redirect_scheme::build_finish_client(self.fex.cookie_jar()).map_err(to_status)?;

        // The token is captured from the redirect, not the response body.
        let _ = client
            .get(&ia.url)
            .header("X-Authentik-Platform-Auth-DTH", &dth)
            .send()
            .await;

        let final_url = captured
            .lock()
            .map_err(|_| Status::internal("failed to read captured redirect"))?
            .take()
            .ok_or_else(|| Status::internal("interactive auth did not reach finish redirect"))?;

        if final_url.host_str() != Some("platform") || final_url.path() != "/finished" {
            return Err(Status::internal(format!(
                "failed to extract code from final URL: {final_url}"
            )));
        }

        let token = final_url
            .query_pairs()
            .find(|(k, _)| k == QS_TOKEN)
            .map(|(_, v)| v.into_owned())
            .ok_or_else(|| Status::internal("finish redirect missing auth token"))?;

        let auth = AuthComponent::new(self.ctx.clone());
        let res = auth
            .token_auth(Request::new(TokenAuthRequest {
                username: self.username.clone(),
                token,
            }))
            .await?;

        let session_id = res.into_inner().session_id;
        self.result = Some(InteractiveAuthResult::PamSuccess);
        self.session_id = Some(session_id.clone());
        Ok(InteractiveChallenge {
            txid: self.id.clone(),
            finished: true,
            result: i32::from(InteractiveAuthResult::PamSuccess),
            session_id,
            ..Default::default()
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashMap;

    use authentik_client::{
        apis::configuration::Configuration,
        models::{
            AccessDeniedChallenge, AuthenticatorValidationChallenge, ChallengeTypes,
            DeviceChallenge, DeviceClassesEnum, IdentificationChallenge, PasswordChallenge,
        },
    };
    use httptest::{Expectation, Server, matchers::*, responders::json_encoded};
    use tokio::sync::RwLock;

    use super::*;
    use crate::{cfg::domain::DomainConfig, context::testutils::test_context};

    fn test_domain(server: &Server) -> Arc<LoadedDomain> {
        let mut api = Configuration::new();
        api.base_path = server.url_str("/").trim_end_matches('/').to_string();
        Arc::new(LoadedDomain {
            cfg: DomainConfig {
                enabled: true,
                authentik_url: server.url_str("/").trim_end_matches('/').to_string(),
                domain: "test-domain".to_string(),
                fallback_token: String::new(),
                token: "test-token".to_string(),
                ..Default::default()
            },
            api,
            remote: Arc::new(RwLock::new(None)),
            brand: Arc::new(RwLock::new(None)),
            healthy: Arc::default(),
        })
    }

    async fn new_txn(server: &Server) -> InteractiveAuthTransaction {
        InteractiveAuthTransaction::new(
            "test-txid".to_string(),
            test_context().await,
            test_domain(server),
            "test-flow".to_string(),
            "akadmin".to_string(),
        )
        .await
        .unwrap()
    }

    fn expect_flow_get(server: &Server, challenge: ChallengeTypes) {
        server.expect(
            Expectation::matching(request::method_path("GET", "/flows/executor/test-flow/"))
                .respond_with(json_encoded(challenge)),
        );
    }

    /// Mocks a POST solving the stage whose request body contains
    /// `component`, e.g. `"ak-stage-identification"` or `"ak-stage-password"`
    /// (the component tag of `FlowChallengeResponseRequest`) — needed since
    /// both submissions share the same method/path and must be disambiguated
    /// to avoid matching out of submission order.
    fn expect_flow_solve(server: &Server, component: &str, challenge: ChallengeTypes) {
        server.expect(
            Expectation::matching(all_of![
                request::method_path("POST", "/flows/executor/test-flow/"),
                request::body(matches(component)),
            ])
            .respond_with(json_encoded(challenge)),
        );
    }

    fn identification_challenge(password_fields: bool) -> ChallengeTypes {
        ChallengeTypes::AkStageIdentification(IdentificationChallenge {
            password_fields,
            ..Default::default()
        })
    }

    fn password_challenge() -> ChallengeTypes {
        ChallengeTypes::AkStagePassword(PasswordChallenge::new(
            "akadmin".to_string(),
            String::new(),
        ))
    }

    #[tokio::test]
    async fn get_next_challenge_maps_access_denied_to_perm_denied() {
        let server = Server::run();
        expect_flow_get(&server, identification_challenge(false));
        expect_flow_solve(&server, "ak-stage-identification", password_challenge());
        expect_flow_solve(
            &server,
            "ak-stage-password",
            ChallengeTypes::AkStageAccessDenied(AccessDeniedChallenge {
                error_message: Some("Invalid credentials".to_string()),
                ..AccessDeniedChallenge::new("akadmin".to_string(), String::new())
            }),
        );

        let mut txn = new_txn(&server).await;
        let challenge = txn.get_next_challenge().await.unwrap();

        assert!(!challenge.finished);
        assert_eq!(challenge.component, "ak-stage-password");
        assert_eq!(challenge.prompt, PASSWORD_PROMPT);
        assert_eq!(
            challenge.prompt_meta,
            i32::from(PromptMeta::PamPromptEchoOff)
        );

        let err = txn.solve_challenge("hunter2".to_string()).await.unwrap();
        assert!(err.is_none());

        let challenge = txn.get_next_challenge().await.unwrap();

        assert!(challenge.finished);
        assert_eq!(
            challenge.result,
            i32::from(InteractiveAuthResult::PamPermDenied)
        );
        assert_eq!(challenge.prompt, "Invalid credentials");
        assert_eq!(challenge.prompt_meta, i32::from(PromptMeta::PamErrorMsg));
    }

    #[tokio::test]
    async fn get_next_challenge_surfaces_webauthn_as_binary_prompt() {
        let server = Server::run();
        expect_flow_get(&server, identification_challenge(false));
        expect_flow_solve(&server, "ak-stage-identification", password_challenge());

        let mut device_challenge = HashMap::new();
        device_challenge.insert(
            "challenge".to_string(),
            serde_json::Value::String("test-challenge".to_string()),
        );
        device_challenge.insert(
            "rpId".to_string(),
            serde_json::Value::String("example.com".to_string()),
        );
        expect_flow_solve(
            &server,
            "ak-stage-password",
            ChallengeTypes::AkStageAuthenticatorValidate(AuthenticatorValidationChallenge::new(
                "akadmin".to_string(),
                String::new(),
                vec![DeviceChallenge::new(
                    DeviceClassesEnum::Webauthn,
                    "test-device".to_string(),
                    device_challenge,
                    None,
                )],
                vec![],
            )),
        );

        let mut txn = new_txn(&server).await;
        let challenge = txn.get_next_challenge().await.unwrap();

        assert!(!challenge.finished);
        assert_eq!(challenge.component, "ak-stage-password");
        assert_eq!(challenge.prompt, PASSWORD_PROMPT);
        assert_eq!(
            challenge.prompt_meta,
            i32::from(PromptMeta::PamPromptEchoOff)
        );

        let err = txn.solve_challenge("hunter2".to_string()).await.unwrap();
        assert!(err.is_none());

        let challenge = txn.get_next_challenge().await.unwrap();

        assert!(!challenge.finished);
        assert_eq!(
            challenge.prompt_meta,
            i32::from(PromptMeta::PamBinaryPrompt)
        );
    }

    #[tokio::test]
    async fn get_next_challenge_returns_bare_challenge_for_combined_password_field() {
        let server = Server::run();
        expect_flow_get(&server, identification_challenge(true));

        let mut txn = new_txn(&server).await;
        let challenge = txn.get_next_challenge().await.unwrap();

        assert!(!challenge.finished);
        assert!(challenge.prompt.is_empty());
    }

    #[tokio::test]
    async fn get_next_challenge_returns_password_prompt_for_password_stage() {
        let server = Server::run();
        expect_flow_get(&server, identification_challenge(false));
        expect_flow_solve(&server, "ak-stage-identification", password_challenge());

        let mut txn = new_txn(&server).await;
        let challenge = txn.get_next_challenge().await.unwrap();

        assert!(!challenge.finished);
        assert_eq!(challenge.component, "ak-stage-password");
        assert_eq!(challenge.prompt, PASSWORD_PROMPT);
        assert_eq!(
            challenge.prompt_meta,
            i32::from(PromptMeta::PamPromptEchoOff)
        );
    }
}
