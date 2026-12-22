use std::sync::Arc;

use ak_platform::{
    generated::session::{
        CloseSessionRequest, CloseSessionResponse, CreateSessionRequest, CreateSessionResponse,
        OpenSessionRequest, SessionStatusRequest, SessionStatusResponse,
        session_manager_server::{SessionManager, SessionManagerServer},
    },
    paths::SysdSocketID,
};
use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use eyre::Result;
use rand::Rng as _;
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;
use tonic::{Request, Response, Status};

use crate::{
    components::{Component, SysdContext},
    state::SessionRecord,
};

#[cfg(target_os = "linux")]
mod home;
#[cfg(any(target_os = "linux", windows, test))]
mod picture;
mod terminate;
#[cfg(any(windows, test))]
pub(crate) mod wts;

/// How long a sign-in may stay unopened before it is dropped: an `ak-pam` auth without
/// a session (a screen unlock, `sudo`), or a Windows sign-in whose logon never came.
const UNOPENED_TTL_SECS: i64 = 60 * 60;

/// A sign-in's session record was opened: by `ak-pam` on Linux, or when its Windows
/// session logged on or unlocked. Unlike [`SessionOpened`], also fires on Windows.
#[derive(Clone, Debug)]
pub struct SessionRecordOpened {
    pub record_id: String,
}

/// A user session was opened (a login or an SSH session).
#[derive(Clone, Debug)]
pub struct SessionOpened {
    pub session_id: String,
    pub pid: u32,
}

pub struct SessionComponent {
    ctx: SysdContext,
}

impl SessionComponent {
    pub fn new(ctx: SysdContext) -> Self {
        #[cfg(windows)]
        {
            let hctx = ctx.clone();
            ctx.events.on(move |ev: wts::WtsSessionChanged| {
                let ctx = hctx.clone();
                async move {
                    let store = ctx.state.sessions();
                    let now = chrono::Utc::now().timestamp();
                    match wts::handle_change(&store, ev, &wts::sys::Windows, now).await {
                        Ok(Some(record_id)) => {
                            picture::signed_in(&ctx, &record_id, ev.session_id).await;
                            ctx.events.dispatch(SessionRecordOpened { record_id });
                        }
                        Ok(None) => {}
                        Err(e) => tracing::warn!(?ev, "failed to apply session change: {e:?}"),
                    }
                }
            });
        }
        Self { ctx }
    }

    /// Creates a new session record
    ///
    /// `expires_at` (unix seconds) is only recorded when the active domain's
    /// `auth_terminate_session_on_expiry` flag is set; otherwise the session
    /// has no expiry and is never auto-terminated.
    pub async fn new_session(
        &self,
        username: String,
        raw_token: String,
        expires_at: Option<i64>,
        wts_session_id: Option<u32>,
    ) -> Result<SessionRecord> {
        let mut id_bytes = [0_u8; 48];
        rand::rng().fill_bytes(&mut id_bytes);
        // URL-safe alphabet: ak-pam embeds this id verbatim into a filesystem
        // path (session_data.rs), so it must never contain '/' or '+'.
        let id = BASE64_URL_SAFE_NO_PAD.encode(id_bytes);

        let token_hash = {
            let mut hasher = Sha256::new();
            hasher.update(raw_token.as_bytes());
            hex::encode(hasher.finalize())
        };

        let terminate_on_expiry = match self.ctx.domains.active().await {
            Ok(d) => d
                .remote
                .read()
                .await
                .as_ref()
                .is_some_and(|r| r.auth_terminate_session_on_expiry),
            Err(_) => false,
        };

        let record = SessionRecord {
            id: id.clone(),
            username,
            token_hash,
            expires_at: if terminate_on_expiry {
                expires_at
            } else {
                None
            },
            created_at: chrono::Utc::now().timestamp(),
            pid: None,
            ppid: None,
            local_socket: None,
            opened: false,
            ssh_public_key: None,
            wts_session_id,
            pid_started_at: None,
        };
        self.ctx.state.sessions().insert(&record).await?;
        Ok(record)
    }

    /// Drops sign-ins that were never opened, so they don't pile up.
    async fn prune_unopened(&self, now: i64) {
        let sessions = match self.ctx.state.sessions().all().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("failed to list sessions: {e:?}");
                return;
            }
        };
        for session in sessions {
            if session.opened || session.created_at > now - UNOPENED_TTL_SECS {
                continue;
            }
            if let Err(e) = self.ctx.state.sessions().delete(&session.id).await {
                tracing::warn!(session = session.id, "failed to delete session: {e:?}");
            }
        }
    }

    async fn check_expired_sessions(&self) {
        let now = chrono::Utc::now().timestamp();
        self.prune_unopened(now).await;
        let sessions = match self.ctx.state.sessions().all_opened().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("failed to list opened sessions: {e:?}");
                return;
            }
        };
        for session in sessions {
            let Some(expires_at) = session.expires_at else {
                continue;
            };
            if expires_at > now {
                continue;
            }
            if let Err(e) = terminate::terminate_session(&session).await {
                tracing::warn!(session = session.id, "failed to terminate session: {e:?}");
            }
            if let Err(e) = self.ctx.state.sessions().delete(&session.id).await {
                tracing::warn!(session = session.id, "failed to delete session: {e:?}");
            }
        }
    }
}

#[tonic::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Component for SessionComponent {
    fn id() -> &'static str {
        "session"
    }

    async fn start(&self, cancel: CancellationToken) -> Result<()> {
        let this = Self {
            ctx: self.ctx.clone(),
        };
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                tokio::select! {
                    _ = interval.tick() => this.check_expired_sessions().await,
                    () = cancel.cancelled() => return,
                }
            }
        });
        Ok(())
    }

    fn register(self: Arc<Self>, socket: SysdSocketID, routes: &mut tonic::service::RoutesBuilder) {
        if matches!(socket, SysdSocketID::Default) {
            routes.add_service(SessionManagerServer::from_arc(self));
        }
    }
}

#[tonic::async_trait]
impl SessionManager for SessionComponent {
    async fn session_status(
        &self,
        request: Request<SessionStatusRequest>,
    ) -> Result<Response<SessionStatusResponse>, Status> {
        let req = request.into_inner();
        match self
            .ctx
            .state
            .sessions()
            .get(&req.session_id)
            .await
            .map_err(crate::util::to_status)?
        {
            Some(session) => Ok(Response::new(SessionStatusResponse {
                success: true,
                error: String::new(),
                expiry: session.expires_at.map(|s| pbjson_types::Timestamp {
                    seconds: s,
                    nanos: 0,
                }),
            })),
            None => Ok(Response::new(SessionStatusResponse {
                success: false,
                error: "session not found".to_owned(),
                expiry: None,
            })),
        }
    }

    async fn open_session(
        &self,
        request: Request<OpenSessionRequest>,
    ) -> Result<Response<CreateSessionResponse>, Status> {
        let req = request.into_inner();
        let mut session = self
            .ctx
            .state
            .sessions()
            .get(&req.session_id)
            .await
            .map_err(crate::util::to_status)?
            .ok_or_else(|| Status::not_found("session not found"))?;

        session.opened = true;
        session.pid = Some(req.pid);
        session.ppid = Some(req.ppid);
        session.local_socket = Some(req.local_socket);
        self.ctx
            .state
            .sessions()
            .update(&session)
            .await
            .map_err(crate::util::to_status)?;

        #[cfg(target_os = "linux")]
        {
            let created = home::ensure(&self.ctx, &session.username).await;
            picture::signed_in(&self.ctx, &session.username, created).await;
        }

        self.ctx.events.dispatch(SessionOpened {
            session_id: session.id.clone(),
            pid: req.pid,
        });
        self.ctx.events.dispatch(SessionRecordOpened {
            record_id: session.id.clone(),
        });

        Ok(Response::new(CreateSessionResponse {
            success: true,
            session_id: session.id,
        }))
    }

    async fn create_session(
        &self,
        request: Request<CreateSessionRequest>,
    ) -> Result<Response<CreateSessionResponse>, Status> {
        let req = request.into_inner();

        let Some(auth) = self
            .ctx
            .registry
            .get::<crate::components::auth::AuthComponent>("auth")
        else {
            return Err(Status::invalid_argument("no auth component"));
        };

        let mut ssh_public_key = None;
        let token = match (req.ssh_auth, req.token) {
            (Some(ssh), None) => {
                let (cert, auth) = auth.extract_ssh_cert_token(&ssh)?;
                ssh_public_key = Some(
                    ssh_key::PublicKey::from(cert.public_key().clone())
                        .to_openssh()
                        .map_err(crate::util::to_status)?,
                );
                auth
            }
            (None, Some(token)) => token,
            _ => {
                return Err(Status::invalid_argument(
                    "only one of ssh_auth or token allowed/required",
                ));
            }
        };

        let validated_token = auth
            .validate_token(token.clone(), None)
            .await
            .map_err(|e| Status::from_error(e.into()))?;

        let mut session = self
            .new_session(
                req.username.clone(),
                token.clone(),
                Some(validated_token.claims.exp.timestamp()),
                None,
            )
            .await
            .map_err(|e| Status::from_error(e.into()))?;

        session.opened = true;
        session.pid = Some(req.pid);
        session.ppid = Some(req.ppid);
        session.local_socket = None;
        session.ssh_public_key = ssh_public_key;
        self.ctx
            .state
            .sessions()
            .update(&session)
            .await
            .map_err(crate::util::to_status)?;

        #[cfg(target_os = "linux")]
        {
            let created = home::ensure(&self.ctx, &session.username).await;
            picture::signed_in(&self.ctx, &session.username, created).await;
        }

        self.ctx.events.dispatch(SessionOpened {
            session_id: session.id.clone(),
            pid: req.pid,
        });

        Ok(Response::new(CreateSessionResponse {
            success: true,
            session_id: session.id,
        }))
    }

    async fn close_session(
        &self,
        request: Request<CloseSessionRequest>,
    ) -> Result<Response<CloseSessionResponse>, Status> {
        let req = request.into_inner();
        self.ctx
            .state
            .sessions()
            .delete(&req.session_id)
            .await
            .map_err(crate::util::to_status)?;
        Ok(Response::new(CloseSessionResponse { success: true }))
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::context::testutils::test_context;

    // ak-pam embeds the session id verbatim into a filesystem path
    // (`/tmp/.aksm-{id}`); a standard-alphabet base64 id can contain '/' or
    // '+', which previously broke that file creation intermittently
    // (~63% of the time, since 48 random bytes -> 64 base64 chars).
    #[tokio::test]
    async fn test_session_id_is_filesystem_safe() {
        let session = SessionComponent::new(test_context().await);
        for _ in 0..100 {
            let record = session
                .new_session("akadmin".to_string(), "token".to_string(), None, None)
                .await
                .expect("create session");
            assert!(
                record
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "session id contains filesystem-unsafe characters: {}",
                record.id
            );
        }
    }
}
