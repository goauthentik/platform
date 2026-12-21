//! Hands a sign-in to the OS with authentik over to the user's desktop agent.
//!
//! See `os-login-handoff-design.md`.
//!
//! When `TokenAuth` accepts an interactive-auth token (PAM on Linux, the credential
//! provider on Windows), the raw token is kept here, in memory only, next to the session
//! record it created. Once that record is opened, the desktop agent of that OS session
//! can claim it: ak-sysd exchanges it at the CLI provider's token endpoint, together with
//! this device's token and the agent's `DPoP` proof, and hands the agent its own tokens.
//! Neither the sign-in's token nor the device token ever leave ak-sysd.
#![cfg_attr(
    not(any(target_os = "linux", windows)),
    expect(
        dead_code,
        reason = "only registered on Linux and Windows, built elsewhere for tests"
    )
)]

use std::{collections::HashMap, sync::Arc, time::Duration};

use ak_platform::{
    generated::sys_handoff::{
        ClaimRequest, ClaimResponse, HandoffAvailable, RefreshSessionRequest,
        RefreshSessionResponse,
        login_handoff_server::{LoginHandoff, LoginHandoffServer},
    },
    net::server::creds::ProcCredentials,
    paths::SysdSocketID,
};
use authentik_client::apis::endpoints_api::endpoints_agents_connectors_auth_fed_create;
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status};

use self::{
    binding::Caller,
    exchange::{ExchangeRefused, ExchangeRequest},
};
use crate::{
    cfg::domain::{LoadedDomain, user_api_client},
    components::{Component, SysdContext, auth::AuthComponent, session::SessionRecordOpened},
    state::SessionRecord,
    util::to_status,
};

mod binding;
mod exchange;

/// How long a sign-in can be claimed for. The agent is started at logon, so this only
/// needs to cover a slow logon and the agent starting up.
const PENDING_TTL: Duration = Duration::from_mins(15);

struct Pending {
    raw_token: String,
    domain: Arc<LoadedDomain>,
    offered_at: tokio::time::Instant,
}

#[derive(Default)]
struct Store {
    /// Sign-ins waiting to be claimed, by session record ID.
    pending: HashMap<String, Pending>,
    /// Session records whose sign-in was claimed, so the agent may extend them.
    claimed: HashMap<String, Arc<LoadedDomain>>,
}

impl Store {
    fn prune(&mut self, now: tokio::time::Instant) {
        self.pending
            .retain(|_, p| now.duration_since(p.offered_at) < PENDING_TTL);
    }
}

#[derive(Clone)]
pub struct HandoffComponent {
    ctx: SysdContext,
    store: Arc<Mutex<Store>>,
    notify: broadcast::Sender<()>,
}

impl HandoffComponent {
    pub fn new(ctx: SysdContext) -> Self {
        let (notify, _) = broadcast::channel(16);
        let on_open = notify.clone();
        ctx.events.on(move |_: SessionRecordOpened| {
            // Only wakes watchers; nobody listening is fine.
            let _ = on_open.send(());
            async {}
        });
        Self {
            ctx,
            store: Arc::default(),
            notify,
        }
    }

    /// Keeps the token of a sign-in that created session record `record_id`, so the
    /// desktop agent of that session can claim it.
    pub async fn offer(&self, record_id: String, raw_token: String, domain: Arc<LoadedDomain>) {
        tracing::debug!(
            session = record_id,
            "handoff: offering sign-in to the desktop agent"
        );
        let now = tokio::time::Instant::now();
        {
            let mut store = self.store.lock().await;
            store.prune(now);
            store.pending.insert(
                record_id,
                Pending {
                    raw_token,
                    domain,
                    offered_at: now,
                },
            );
        }
        let _ = self.notify.send(());
    }

    #[cfg_attr(
        not(target_os = "linux"),
        expect(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "only Linux asks logind"
        )
    )]
    async fn bound(&self, record: &SessionRecord, caller: &Caller) -> bool {
        #[cfg(target_os = "linux")]
        {
            let facts = binding::linux::facts(record, caller.pid).await;
            let allowed = binding::linux_may_claim(record, caller, &facts);
            tracing::debug!(
                session = record.id,
                allowed,
                ?caller,
                ?facts,
                "handoff: checked caller against sign-in"
            );
            allowed
        }
        #[cfg(windows)]
        {
            let allowed = binding::windows_may_claim(record, caller);
            tracing::debug!(
                session = record.id,
                allowed,
                ?caller,
                record_wts_session = record.wts_session_id,
                "handoff: checked caller against sign-in"
            );
            allowed
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (record, caller);
            false
        }
    }

    /// The newest sign-in `caller` may claim, if any.
    async fn candidate(&self, caller: &Caller) -> Option<(SessionRecord, Arc<LoadedDomain>)> {
        let offered: Vec<(String, Arc<LoadedDomain>)> = {
            let mut store = self.store.lock().await;
            store.prune(tokio::time::Instant::now());
            store
                .pending
                .iter()
                .map(|(id, p)| (id.clone(), Arc::clone(&p.domain)))
                .collect()
        };
        let mut best: Option<(SessionRecord, Arc<LoadedDomain>)> = None;
        for (id, domain) in offered {
            let record = match self.ctx.state.sessions().get(&id).await {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(session = id, "failed to read session: {e:?}");
                    continue;
                }
            };
            if !self.bound(&record, caller).await {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(b, _)| record.created_at > b.created_at)
            {
                best = Some((record, domain));
            }
        }
        best
    }

    /// The claimed session `caller` runs in, if any.
    async fn claimed_session(&self, caller: &Caller) -> Option<(SessionRecord, Arc<LoadedDomain>)> {
        let claimed: Vec<(String, Arc<LoadedDomain>)> = {
            let store = self.store.lock().await;
            store
                .claimed
                .iter()
                .map(|(id, d)| (id.clone(), Arc::clone(d)))
                .collect()
        };
        let mut best: Option<(SessionRecord, Arc<LoadedDomain>)> = None;
        for (id, domain) in claimed {
            let record = match self.ctx.state.sessions().get(&id).await {
                Ok(Some(r)) => r,
                Ok(None) => {
                    // The session ended.
                    self.store.lock().await.claimed.remove(&id);
                    continue;
                }
                Err(e) => {
                    tracing::warn!(session = id, "failed to read session: {e:?}");
                    continue;
                }
            };
            if self.bound(&record, caller).await
                && best
                    .as_ref()
                    .is_none_or(|(b, _)| record.created_at > b.created_at)
            {
                best = Some((record, domain));
            }
        }
        best
    }
}

fn caller<T>(request: &Request<T>) -> Result<Caller, Status> {
    request
        .extensions()
        .get::<ProcCredentials>()
        .map(Caller::from)
        .ok_or_else(|| Status::unauthenticated("unknown caller"))
}

fn available(domain: &LoadedDomain) -> HandoffAvailable {
    HandoffAvailable {
        authentik_url: domain.cfg.authentik_url.clone(),
        domain: domain.cfg.domain.clone(),
    }
}

fn not_found() -> Status {
    Status::not_found("no sign-in to hand over")
}

#[tonic::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Component for HandoffComponent {
    fn id() -> &'static str {
        "handoff"
    }

    fn register(self: Arc<Self>, socket: SysdSocketID, routes: &mut tonic::service::RoutesBuilder) {
        if matches!(socket, SysdSocketID::Default) {
            routes.add_service(LoginHandoffServer::from_arc(self));
        }
    }
}

#[tonic::async_trait]
impl LoginHandoff for HandoffComponent {
    type WatchStream = ReceiverStream<Result<HandoffAvailable, Status>>;

    async fn pending(&self, request: Request<()>) -> Result<Response<HandoffAvailable>, Status> {
        let caller = caller(&request)?;
        let (_, domain) = self.candidate(&caller).await.ok_or_else(not_found)?;
        Ok(Response::new(available(&domain)))
    }

    async fn claim(
        &self,
        request: Request<ClaimRequest>,
    ) -> Result<Response<ClaimResponse>, Status> {
        let caller = caller(&request)?;
        let req = request.into_inner();
        if req.client_id.is_empty() {
            return Err(Status::invalid_argument("missing client_id"));
        }
        let (record, domain) = self.candidate(&caller).await.ok_or_else(not_found)?;
        // Taken before the exchange, so concurrent claims can't both use it.
        let pending = self
            .store
            .lock()
            .await
            .pending
            .remove(&record.id)
            .ok_or_else(not_found)?;

        let result = exchange::exchange(&ExchangeRequest {
            authentik_url: &domain.cfg.authentik_url,
            client_id: &req.client_id,
            scope: &req.scope,
            subject_token: &pending.raw_token,
            device_token: &domain.cfg.token,
            dpop_proof: &req.dpop_proof,
        })
        .await;
        let tokens = match result {
            Ok(tokens) => tokens,
            Err(e) => {
                let refused = e.downcast_ref::<ExchangeRefused>();
                // The server only marks a sign-in used on success, so anything but a rejected
                // token can be tried again, for example with another client ID.
                if refused.is_none_or(|r| r.error != "invalid_grant") {
                    self.store
                        .lock()
                        .await
                        .pending
                        .insert(record.id.clone(), pending);
                }
                tracing::warn!(session = record.id, "failed to hand over sign-in: {e}");
                return Err(match refused {
                    Some(r) => Status::permission_denied(r.to_string()),
                    None => Status::unavailable(e.to_string()),
                });
            }
        };
        self.store
            .lock()
            .await
            .claimed
            .insert(record.id.clone(), Arc::clone(&domain));
        tracing::info!(
            session = record.id,
            user = record.username,
            "handed over sign-in to the desktop agent"
        );
        Ok(Response::new(ClaimResponse {
            authentik_url: domain.cfg.authentik_url.clone(),
            domain: domain.cfg.domain.clone(),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token.unwrap_or_default(),
            scope: tokens.scope.unwrap_or_default(),
        }))
    }

    async fn watch(&self, request: Request<()>) -> Result<Response<Self::WatchStream>, Status> {
        let caller = caller(&request)?;
        let this = self.clone();
        let mut wake = self.notify.subscribe();
        let (tx, rx) = mpsc::channel(4);
        tokio::spawn(async move {
            loop {
                if let Some((record, domain)) = this.candidate(&caller).await {
                    tracing::debug!(session = record.id, "handoff: telling agent of sign-in");
                    if tx.send(Ok(available(&domain))).await.is_err() {
                        return;
                    }
                }
                tokio::select! {
                    r = wake.recv() => {
                        if matches!(r, Err(broadcast::error::RecvError::Closed)) {
                            return;
                        }
                    }
                    () = tx.closed() => return,
                    () = this.ctx.cancel.cancelled() => return,
                }
            }
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }

    async fn refresh_session(
        &self,
        request: Request<RefreshSessionRequest>,
    ) -> Result<Response<RefreshSessionResponse>, Status> {
        let caller = caller(&request)?;
        let req = request.into_inner();
        if req.access_token.is_empty() {
            return Err(Status::invalid_argument("missing access_token"));
        }
        let (mut record, domain) = self.claimed_session(&caller).await.ok_or_else(not_found)?;

        // The same call SSH logins renew with: authentik checks the user is still allowed on
        // this device and issues a new device authentication token.
        let api =
            user_api_client(&domain.cfg.authentik_url, &req.access_token).map_err(to_status)?;
        let issued =
            endpoints_agents_connectors_auth_fed_create(&api, &ak_platform_facts::hostname())
                .await
                .map_err(|e| Status::permission_denied(format!("session not renewed: {e}")))?;

        let auth = self
            .ctx
            .registry
            .get::<AuthComponent>(AuthComponent::id())
            .ok_or_else(|| Status::internal("auth component not registered"))?;
        let remote =
            domain.remote.read().await.clone().ok_or_else(|| {
                Status::failed_precondition("domain remote config not loaded yet")
            })?;
        let token = auth
            .validate_token(issued.token, Some(remote.clone()))
            .await
            .map_err(|e| Status::from_error(e.into()))?;
        if !token.claims.aud.contains(&remote.device_id) {
            return Err(Status::permission_denied("token audience mismatch"));
        }
        if token.claims.preferred_username != record.username {
            return Err(Status::permission_denied("token is for another user"));
        }

        let exp = token.claims.exp.timestamp();
        if let Some(current) = record.expires_at {
            record.expires_at = Some(current.max(exp));
            self.ctx
                .state
                .sessions()
                .update(&record)
                .await
                .map_err(to_status)?;
        }
        Ok(Response::new(RefreshSessionResponse {
            expires_at: record
                .expires_at
                .map(|seconds| pbjson_types::Timestamp { seconds, nanos: 0 }),
        }))
    }
}
