use std::sync::Arc;

use ak_meta::full_version;
use ak_platform::{
    generated::ping::{
        CapabilitiesResponse, PingResponse,
        capabilities_response::Capability,
        ping_server::{Ping, PingServer},
    },
    paths::SysdSocketID,
};
use authentik_client::models::LicenseStatusEnum;
use tonic::{Request, Response, Status};

use crate::components::{Component, SysdContext};

pub struct PingComponent {
    ctx: SysdContext,
}

impl PingComponent {
    pub fn new(ctx: SysdContext) -> Self {
        Self { ctx }
    }
}

#[tonic::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Component for PingComponent {
    fn id() -> &'static str {
        "ping"
    }

    fn register(self: Arc<Self>, socket: SysdSocketID, routes: &mut tonic::service::RoutesBuilder) {
        if matches!(socket, SysdSocketID::Default) {
            routes.add_service(PingServer::from_arc(self));
        }
    }
}

#[tonic::async_trait]
impl Ping for PingComponent {
    async fn ping(&self, _request: Request<()>) -> Result<Response<PingResponse>, Status> {
        Ok(Response::new(PingResponse {
            component: "sysd".to_owned(),
            version: full_version(),
            server_version: String::new(),
        }))
    }

    async fn capabilities(
        &self,
        _request: Request<()>,
    ) -> Result<Response<CapabilitiesResponse>, Status> {
        let mut capabilities = vec![];

        if self.ctx.cfg.read().await.debug {
            capabilities.push(i32::from(Capability::Debug));
        }
        if cfg!(windows) && self.ctx.cfg.read().await.accounts.shows_other_user_tile() {
            capabilities.push(i32::from(Capability::AuthOtherUserTile));
        }

        if let Ok(active) = self.ctx.domains.active().await
            && let Some(remote) = active.remote.read().await.as_ref()
            && let Some(status) = remote.license_status
            && status != LicenseStatusEnum::Unlicensed
        {
            capabilities.push(i32::from(Capability::AuthInteractive));
        }

        Ok(Response::new(CapabilitiesResponse { capabilities }))
    }
}
