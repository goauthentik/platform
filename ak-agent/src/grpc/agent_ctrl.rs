use ak_platform::generated::{
    agent::{RequestHeader, ResponseHeader},
    agent_ctrl::{
        CurrentProfileResponse, ListProfilesResponse, PrepareDpopKeyRequest,
        PrepareDpopKeyResponse, SetupRequest, SetupResponse, agent_ctrl_server::AgentCtrl,
    },
};
use tonic::{Request, Response, Status};

use crate::{config::ConfigV1Profile, grpc::AgentGRPCServer};

#[tonic::async_trait]
impl AgentCtrl for AgentGRPCServer {
    async fn list_profiles(
        &self,
        _request: Request<()>,
    ) -> Result<Response<ListProfilesResponse>, Status> {
        Ok(Response::new(ListProfilesResponse {
            header: Some(ResponseHeader { successful: true }),
            profiles: self.agent.list_profiles().await,
        }))
    }

    async fn setup(
        &self,
        request: Request<SetupRequest>,
    ) -> Result<Response<SetupResponse>, Status> {
        let req = request.into_inner();
        let profile_name = req
            .header
            .ok_or_else(|| Status::invalid_argument("missing header"))?
            .profile;
        if let Err(e) = self
            .agent
            .setup_profile(
                &profile_name,
                ConfigV1Profile::from_tokens(
                    req.authentik_url,
                    req.app_slug,
                    req.client_id,
                    req.access_token,
                    req.refresh_token,
                ),
                req.dpop_bound,
            )
            .await
        {
            tracing::warn!("failed to save config: {e:?}");
            return Err(Status::from_error(e.into()));
        }
        Ok(Response::new(SetupResponse {
            header: Some(ResponseHeader { successful: true }),
        }))
    }

    async fn prepare_dpop_key(
        &self,
        request: Request<PrepareDpopKeyRequest>,
    ) -> Result<Response<PrepareDpopKeyResponse>, Status> {
        let req = request.into_inner();
        let profile_name = req
            .header
            .ok_or_else(|| Status::invalid_argument("missing header"))?
            .profile;
        let (signer, hardware_backed) = self
            .agent
            .prepare_dpop_key(&profile_name, req.authentik_url, req.app_slug)
            .await
            .map_err(|e| Status::from_error(e.into()))?;
        let dpop_jkt =
            crate::dpop::thumbprint(signer.as_ref()).map_err(|e| Status::from_error(e.into()))?;
        Ok(Response::new(PrepareDpopKeyResponse {
            header: Some(ResponseHeader { successful: true }),
            dpop_jkt,
            hardware_backed,
        }))
    }

    async fn switch_profile(
        &self,
        request: Request<RequestHeader>,
    ) -> Result<Response<ResponseHeader>, Status> {
        let new_profile = request.into_inner().profile;
        {
            let mut cfg = self.agent.cfg.write().await;
            cfg.active_profile.clone_from(&new_profile);
        }
        if let Err(e) = self.agent.cfg.save().await {
            tracing::warn!("failed to save config: {e:?}");
            return Err(Status::from_error(e.into()));
        }
        tracing::debug!(profile = new_profile, "Switched active profile");
        Ok(Response::new(ResponseHeader { successful: true }))
    }

    async fn current_profile(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CurrentProfileResponse>, Status> {
        let cfg = self.agent.cfg.read().await;
        Ok(Response::new(CurrentProfileResponse {
            header: Some(ResponseHeader { successful: true }),
            profile: cfg.active_profile.clone(),
        }))
    }

    async fn delete_profile(
        &self,
        request: Request<RequestHeader>,
    ) -> Result<Response<ResponseHeader>, Status> {
        let profile = request.into_inner().profile;
        if let Err(e) = self.agent.delete_profile(&profile).await {
            tracing::warn!("failed to delete profile: {e:?}");
            return Err(Status::from_error(e.into()));
        }
        Ok(Response::new(ResponseHeader { successful: true }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ak_platform::{
        events::EventBus,
        generated::agent_ctrl::ProfileStatus,
        shared::AuthentikClaims,
        storage::cfgmgr::{ConfigManager, testutils::test_config_manager},
    };
    use chrono::{TimeDelta, Utc};
    use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};

    use super::*;
    use crate::{
        Agent,
        config::ConfigV1,
        token::{
            global::GlobalTokenManager,
            testutils::{gtm_test_lock, spawn_http_once},
        },
    };

    fn fake_access_token(username: &str) -> String {
        let claims = AuthentikClaims {
            iss: "https://authentik.example".to_string(),
            sub: None,
            aud: vec!["client".to_string()],
            exp: Utc::now() + TimeDelta::hours(1),
            iat: Utc::now(),
            jti: None,
            preferred_username: username.to_string(),
        };
        encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(b"test").unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn list_profiles_reports_failed_profile_without_aborting() {
        let _guard = gtm_test_lock().lock().unwrap_or_else(|e| e.into_inner());

        let jwks_url = spawn_http_once("HTTP/1.1 200 OK", r#"{"keys":[]}"#).await;

        let cfg = test_config_manager::<ConfigV1>();
        cfg.write().await.profiles.insert(
            "good".to_string(),
            ConfigV1Profile::from_tokens(
                jwks_url,
                "app".to_string(),
                "client".to_string(),
                fake_access_token("alice"),
                "refresh".to_string(),
            ),
        );

        let gtm = GlobalTokenManager::new(Arc::clone(&cfg), EventBus::new())
            .await
            .unwrap();

        // Added *after* the manager was built, bypassing new_verified
        // entirely: reproduces "profile in config with no live manager".
        cfg.write().await.profiles.insert(
            "bad".to_string(),
            ConfigV1Profile::from_tokens(
                "http://127.0.0.1:1".to_string(),
                "app".to_string(),
                "client".to_string(),
                "access".to_string(),
                "refresh".to_string(),
            ),
        );

        let agent = Arc::new(Agent {
            cfg,
            gtm: Arc::new(gtm),
            bus: EventBus::new(),
            pending_dpop: crate::agent::PendingDpopKeys::default(),
        });
        let server = AgentGRPCServer::new(agent);

        let resp = server
            .list_profiles(Request::new(()))
            .await
            .unwrap()
            .into_inner();

        assert_eq!(resp.profiles.len(), 2);

        let good = resp.profiles.iter().find(|p| p.name == "good").unwrap();
        assert_eq!(good.status, ProfileStatus::Active as i32);
        assert_eq!(good.username, "alice");

        let bad = resp.profiles.iter().find(|p| p.name == "bad").unwrap();
        assert_eq!(bad.status, ProfileStatus::Failed as i32);
    }

    #[tokio::test]
    async fn delete_active_profile_switches_to_remaining() {
        let _guard = gtm_test_lock().lock().unwrap_or_else(|e| e.into_inner());

        let dir = tempfile::tempdir().unwrap();
        let cfg = ConfigManager::<ConfigV1>::new(
            dir.path().join("config.json").to_string_lossy().to_string(),
        )
        .await
        .unwrap();
        let gtm = GlobalTokenManager::new(Arc::clone(&cfg), EventBus::new())
            .await
            .unwrap();
        {
            let mut c = cfg.write().await;
            for name in ["a", "b"] {
                c.profiles.insert(
                    name.to_string(),
                    ConfigV1Profile::from_tokens(
                        "http://127.0.0.1:1".to_string(),
                        "app".to_string(),
                        "client".to_string(),
                        "access".to_string(),
                        "refresh".to_string(),
                    ),
                );
            }
            c.active_profile = "a".to_string();
        }
        let server = AgentGRPCServer::new(Arc::new(Agent {
            cfg: Arc::clone(&cfg),
            gtm: Arc::new(gtm),
            bus: EventBus::new(),
            pending_dpop: crate::agent::PendingDpopKeys::default(),
        }));

        let header = |p: &str| {
            Request::new(RequestHeader {
                profile: p.to_string(),
            })
        };
        server.delete_profile(header("a")).await.unwrap();
        assert!(server.delete_profile(header("missing")).await.is_err());

        let c = cfg.read().await;
        assert!(!c.profiles.contains_key("a"));
        assert_eq!(c.active_profile, "b");
    }

    #[test]
    fn username_survives_unreadable_token() {
        let mut p = ConfigV1Profile::from_tokens(
            "https://authentik.example".into(),
            "app".into(),
            "client".into(),
            fake_access_token("alice"),
            "rt".into(),
        );
        assert_eq!(p.username, "alice");
        p.set_access_token("");
        assert_eq!(p.username, "alice");
    }
}
