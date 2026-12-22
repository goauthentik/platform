use ak_platform::{
    generated::{
        agent::Token,
        sys_auth::{
            NewAccountRequest, NewAccountResponse, SshCertAuthRequest, SshCertAuthResponse,
            TokenAuthRequest, TokenAuthResponse, system_auth_token_server::SystemAuthToken,
        },
    },
    shared::{
        AuthentikClaims, EXT_AUTHENTIK_PLATFORM_SSH_HOST_KEY, EXT_AUTHENTIK_PLATFORM_SSH_TOKEN,
    },
};
use authentik_client::models::AgentConfig;
use eyre::Result;
use jsonwebtoken::{DecodingKey, TokenData, Validation, decode, decode_header, jwk::JwkSet};
use ssh_key::{Certificate, PublicKey};
use subtle::ConstantTimeEq as _;
use tonic::{Request, Response, Status};

use crate::{components::auth::AuthComponent, util::to_status};

impl AuthComponent {
    /// Returns whether the cert's embedded host-key extension matches one of the
    /// locally-trusted SSH host public keys.
    fn verify_cert_host_key(cert: &Certificate) -> Result<bool> {
        let ext_host_key = cert
            .extensions()
            .0
            .get(EXT_AUTHENTIK_PLATFORM_SSH_HOST_KEY)
            .ok_or_else(|| eyre::eyre!("invalid cert (no host key ext)"))?;
        let given = PublicKey::from_openssh(ext_host_key)?.to_bytes()?;
        Ok(Self::local_host_keys()?
            .iter()
            .any(|hk| bool::from(hk.as_slice().ct_eq(given.as_slice()))))
    }

    /// Reads locally-trusted SSH host public keys.
    fn local_host_keys() -> Result<Vec<Vec<u8>>> {
        let vendor = ak_platform_facts::vendor::gather();
        let Some(serde_json::Value::Array(keys)) = vendor.get("ssh_host_keys") else {
            tracing::debug!("No ssh_host_keys!");
            return Ok(vec![]);
        };
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let Some(k) = k.as_str() else { continue };
            let kk = k.strip_prefix("localhost ").unwrap_or(k);
            match PublicKey::from_openssh(kk) {
                Ok(pk) => out.push(pk.to_bytes()?),
                Err(e) => tracing::warn!("failed to parse local host key: {e:?}"),
            }
        }
        Ok(out)
    }

    pub async fn validate_token(
        &self,
        raw_token: String,
        remote: Option<AgentConfig>,
    ) -> Result<TokenData<AuthentikClaims>> {
        let remote =
            if let Some(r) = remote {
                r
            } else {
                let active = self.ctx.domains.active().await.map_err(to_status)?;
                active.remote.read().await.clone().ok_or_else(|| {
                    Status::failed_precondition("domain remote config not loaded yet")
                })?
            };

        let jwks_value = serde_json::to_value(&remote.jwks_auth).map_err(to_status)?;
        let jwks: JwkSet = serde_json::from_value(jwks_value).map_err(to_status)?;

        let header = decode_header(&raw_token).map_err(to_status)?;
        let kid = header
            .kid
            .ok_or_else(|| Status::invalid_argument("token is missing a kid"))?;
        let jwk = jwks
            .find(&kid)
            .ok_or_else(|| Status::invalid_argument("unknown signing key"))?;
        let key = DecodingKey::from_jwk(jwk).map_err(to_status)?;

        let mut validation = Validation::new(header.alg);
        validation.validate_aud = false;
        validation.validate_nbf = true;
        let data = decode::<AuthentikClaims>(&raw_token, &key, &validation).map_err(to_status)?;
        Ok(data)
    }

    pub fn extract_ssh_cert_token(&self, ssh_auth: &str) -> Result<(Certificate, String), Status> {
        let cert = Certificate::from_openssh(ssh_auth).map_err(to_status)?;

        let ext_token = cert
            .extensions()
            .0
            .get(EXT_AUTHENTIK_PLATFORM_SSH_TOKEN)
            .ok_or_else(|| Status::invalid_argument("invalid cert (no token ext)"))?
            .clone();

        if !Self::verify_cert_host_key(&cert).map_err(to_status)? {
            return Err(Status::permission_denied("certificate has wrong host-key"));
        }
        Ok((cert, ext_token))
    }

    pub fn local_effective_username(&self, raw: String) -> String {
        #[cfg(unix)]
        {
            use crate::components::{Component as _, directory::DirectoryComponent};

            let Some(dir) = self
                .ctx
                .registry
                .get::<DirectoryComponent>(DirectoryComponent::id())
            else {
                tracing::warn!("failed to get directory component");
                return raw;
            };
            dir.clean_name(&raw)
        }
        #[cfg(not(unix))]
        raw
    }
}

#[tonic::async_trait]
impl SystemAuthToken for AuthComponent {
    async fn ssh_cert_auth(
        &self,
        request: Request<SshCertAuthRequest>,
    ) -> Result<Response<SshCertAuthResponse>, Status> {
        let req = request.into_inner();
        let (cert, ext_token) =
            self.extract_ssh_cert_token(&format!("{} {}", req.r#type, req.b64key))?;

        let res = self
            .token_auth(Request::new(TokenAuthRequest {
                username: req.user,
                token: ext_token,
            }))
            .await?;
        let Some(token) = res.into_inner().token else {
            return Err(Status::unauthenticated("failed token authentication"));
        };

        let pubkey_line = PublicKey::from(cert.signature_key().clone())
            .to_openssh()
            .map_err(|e| Status::from_error(e.into()))?
            .trim()
            .to_owned();

        let principal = &token.preferred_username;
        if principal.contains(['"', '\n', '\r', '\\']) {
            return Err(Status::invalid_argument("invalid characters in username"));
        }
        let lines = vec![format!(
            "cert-authority,principals=\"{principal}\" {pubkey_line}"
        )];
        Ok(Response::new(SshCertAuthResponse { lines }))
    }

    async fn new_account(
        &self,
        request: Request<NewAccountRequest>,
    ) -> Result<Response<NewAccountResponse>, Status> {
        self.new_account_details(request).await
    }

    async fn token_auth(
        &self,
        request: Request<TokenAuthRequest>,
    ) -> Result<Response<TokenAuthResponse>, Status> {
        // The Terminal Services session this sign-in logs on to, read from the caller's
        // pipe token: only the credential provider (SYSTEM, inside LogonUI) gets one.
        // Internal calls (SSH certificates, interactive auth) carry no caller.
        #[cfg(windows)]
        let wts_session_id = {
            use ak_platform::net::server::creds::ProcCredentials;
            let caller = request.extensions().get::<ProcCredentials>();
            crate::components::session::wts::bindable_session(
                caller.is_some_and(ProcCredentials::is_privileged),
                caller.and_then(ProcCredentials::wts_session_id),
            )
        };
        #[cfg(target_os = "linux")]
        let wts_session_id = None;
        let req = request.into_inner();
        let active = self.ctx.domains.active().await.map_err(to_status)?;
        let remote =
            active.remote.read().await.clone().ok_or_else(|| {
                Status::failed_precondition("domain remote config not loaded yet")
            })?;

        let token = self
            .validate_token(req.token.clone(), Some(remote.clone()))
            .await
            .map_err(|e| Status::from_error(e.into()))?;
        if !token
            .claims
            .aud
            .iter()
            .any(|v| v.as_str() == remote.device_id)
        {
            return Err(Status::permission_denied("token audience mismatch"));
        }
        let effective_username =
            self.local_effective_username(token.claims.preferred_username.clone());
        if !req.username.is_empty() && req.username != effective_username {
            tracing::warn!(
                expected = req.username,
                effective = effective_username,
                "Token username mismatch"
            );
            return Err(Status::permission_denied("token username mismatch"));
        }

        #[cfg_attr(
            not(any(target_os = "linux", target_os = "windows")),
            expect(unused_mut, reason = "only mutated where sessions are tracked")
        )]
        let mut session_id = String::new();
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            if let Some(session) = self
                .ctx
                .registry
                .get::<crate::components::session::SessionComponent>("session")
            {
                match session
                    .new_session(
                        token.claims.preferred_username.clone(),
                        req.token.clone(),
                        Some(token.claims.exp.timestamp()),
                        wts_session_id,
                    )
                    .await
                {
                    Ok(rec) => {
                        // Only interactive-auth tokens carry a jti (the server's record of the
                        // sign-in), and only those can be handed over to the desktop agent.
                        if token.claims.jti.as_deref().is_some_and(|j| !j.is_empty())
                            && let Some(handoff) =
                                self.ctx
                                    .registry
                                    .get::<crate::components::handoff::HandoffComponent>("handoff")
                        {
                            handoff
                                .offer(
                                    rec.id.clone(),
                                    req.token.clone(),
                                    std::sync::Arc::clone(&active),
                                )
                                .await;
                        }
                        session_id = rec.id;
                    }
                    Err(e) => {
                        tracing::warn!("failed to create session: {e:?}");
                        return Err(Status::not_found("unable to create session"));
                    }
                }
            } else {
                tracing::debug!("session component not registered, skipping session creation");
            }
        }

        Ok(Response::new(TokenAuthResponse {
            successful: true,
            token: Some(Token {
                preferred_username: token.claims.preferred_username,
                iss: token.claims.iss,
                sub: token.claims.sub.unwrap_or_default(),
                aud: token.claims.aud,
                exp: Some(token.claims.exp.into()),
                nbf: None,
                iat: Some(token.claims.iat.into()),
                jti: token.claims.jti.unwrap_or_default(),
            }),
            session_id,
        }))
    }
}

#[cfg(test)]
mod test {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ak_agent::ssh::txn_keys::{generate_cert, generate_ssh_private_key};

    use super::*;

    fn valid_before() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .saturating_add(5000)
    }

    #[tokio::test]
    async fn test_local_keys() {
        let local = AuthComponent::local_host_keys().unwrap();
        assert!(local.len() > 0);
    }

    #[tokio::test]
    async fn test_host_key_trusted() {
        let ca = generate_ssh_private_key().expect("ca key");

        // A real local host key is trusted.
        let local = AuthComponent::local_host_keys().expect("local host keys");
        let host_key_bytes = local.first().expect("at least one local host key");
        let host_pub = PublicKey::from_bytes(host_key_bytes).expect("decode local host key");
        let cert = generate_cert(&ca, "test-user", host_pub.key_data(), "tok", valid_before())
            .expect("cert gen");
        assert!(
            AuthComponent::verify_cert_host_key(&cert).expect("host key check"),
            "real local host key should be trusted"
        );

        // A throwaway host key is not trusted.
        let bogus = generate_ssh_private_key().expect("bogus host key");
        let cert = generate_cert(
            &ca,
            "test-user",
            bogus.public_key().key_data(),
            "tok",
            valid_before(),
        )
        .expect("cert gen");
        assert!(
            !AuthComponent::verify_cert_host_key(&cert).expect("host key check"),
            "throwaway host key should not be trusted"
        );
    }
}
