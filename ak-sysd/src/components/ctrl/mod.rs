use std::sync::Arc;

use ak_platform::{
    generated::sys_ctrl::{
        Domain, DomainEnrollRequest, DomainEnrollResponse, DomainListResponse,
        TroubleshootInspectResponse,
        system_ctrl_server::{SystemCtrl, SystemCtrlServer},
    },
    paths::SysdSocketID,
};
use eyre::Result;
use tonic::{Request, Response, Status};

use crate::{
    components::{Component, SysdContext},
    state::TroubleshootNode,
    util::to_status,
};

/// A domain was added or removed; the agent restarts every component.
#[derive(Clone, Debug)]
pub struct ConfigChanged;

pub struct CtrlComponent {
    ctx: SysdContext,
}

impl CtrlComponent {
    pub fn new(ctx: SysdContext) -> Self {
        Self { ctx }
    }

    fn validate_domain_name(name: &str) -> Result<(), Status> {
        let valid = !name.is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid {
            return Err(Status::invalid_argument(
                "domain name must match ^[a-zA-Z0-9][a-zA-Z0-9-]*$",
            ));
        }
        Ok(())
    }

    fn node_to_response(node: TroubleshootNode) -> TroubleshootInspectResponse {
        TroubleshootInspectResponse {
            bucket: node.bucket,
            kv: node.kv.into_iter().collect(),
            children: node
                .children
                .into_iter()
                .map(Self::node_to_response)
                .collect(),
        }
    }
}

#[tonic::async_trait]
#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl Component for CtrlComponent {
    fn id() -> &'static str {
        "ctrl"
    }

    fn register(self: Arc<Self>, socket: SysdSocketID, routes: &mut tonic::service::RoutesBuilder) {
        if matches!(socket, SysdSocketID::CTRL) {
            routes.add_service(SystemCtrlServer::from_arc(self));
        }
    }
}

#[tonic::async_trait]
impl SystemCtrl for CtrlComponent {
    async fn domain_list(
        &self,
        _request: Request<()>,
    ) -> Result<Response<DomainListResponse>, Status> {
        let domains = self
            .ctx
            .domains
            .domains()
            .await
            .into_iter()
            .map(|d| Domain::from(&*d))
            .collect();
        let active = if let Ok(d) = self.ctx.domains.active().await {
            Some(Domain::from(&*d))
        } else {
            tracing::info!("No active domain");
            None
        };
        Ok(Response::new(DomainListResponse { active, domains }))
    }

    async fn domain_enroll(
        &self,
        request: Request<DomainEnrollRequest>,
    ) -> Result<Response<DomainEnrollResponse>, Status> {
        let req = request.into_inner();
        Self::validate_domain_name(&req.name)?;

        let cfg = self
            .ctx
            .domains
            .enroll(req.name, req.authentik_url, req.token)
            .await
            .map_err(to_status)?;
        self.ctx.domains.test(&cfg).await.map_err(to_status)?;
        self.ctx
            .domains
            .save_domain(cfg.clone())
            .await
            .map_err(to_status)?;

        // ConfigChanged is dispatched fire-and-forget (watch_config_changes
        // processes it on a separate spawned task), so without this, callers
        // of domain_enroll (e.g. `ak-sysd domains join`) return before
        // `remote`/`brand` are populated, racing any immediate auth attempt
        // against interactive_auth/token_auth's `active.remote` reads.
        if let Err(e) = self.ctx.domains.fetch_remote_config(&cfg.domain).await {
            tracing::warn!(domain = cfg.domain, "post-enroll healthcheck failed: {e:?}");
        }

        self.ctx.events.dispatch(ConfigChanged);

        if let Some(device) = self
            .ctx
            .registry
            .get::<crate::components::device::DeviceComponent>("device")
            && let Err(e) = device.checkin_domain(&cfg.domain).await
        {
            tracing::warn!("post-enroll checkin failed: {e:?}");
        }

        // Go's response never actually sets device_id (`&pb.DomainEnrollResponse{}`) —
        // porting that literal (likely latent-gap) behavior rather than fixing it silently.
        Ok(Response::new(DomainEnrollResponse {
            device_id: String::new(),
        }))
    }

    async fn domain_unenroll(&self, request: Request<Domain>) -> Result<Response<()>, Status> {
        let req = request.into_inner();
        let domains = self.ctx.domains.domains().await;
        let Some(domain) = domains.iter().find(|d| d.cfg.domain == req.name) else {
            return Err(Status::not_found("domain not found"));
        };
        // The next `load_managed` would add it right back.
        if domain.cfg.managed {
            return Err(Status::failed_precondition(
                "domain is managed by the device management profile, remove it there",
            ));
        }
        self.ctx
            .domains
            .delete_domain(&req.name)
            .await
            .map_err(to_status)?;
        self.ctx.events.dispatch(ConfigChanged);
        Ok(Response::new(()))
    }

    async fn troubleshoot_inspect(
        &self,
        _request: Request<()>,
    ) -> Result<Response<TroubleshootInspectResponse>, Status> {
        let node = self.ctx.state.inspect().await.map_err(to_status)?;
        Ok(Response::new(Self::node_to_response(node)))
    }
}

#[cfg(test)]
mod test {
    use ak_platform::generated::sys_ctrl::{Domain, system_ctrl_server::SystemCtrl};
    use tonic::{Code, Request};

    use crate::{
        cfg::domain::DomainConfig,
        components::ctrl::{ConfigChanged, CtrlComponent},
        context::testutils::test_context,
    };

    #[tokio::test]
    async fn test_inspect() {
        let ctrl = CtrlComponent::new(test_context().await);
        let res = ctrl
            .troubleshoot_inspect(Request::new(()))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(res.bucket, "root");
    }

    #[tokio::test]
    async fn unenroll() {
        let ctx = test_context().await;
        for (domain, managed) in [("left", false), ("managed", true)] {
            ctx.domains
                .save_domain(DomainConfig {
                    enabled: true,
                    authentik_url: "https://authentik.example".to_owned(),
                    domain: domain.to_owned(),
                    managed,
                    token: "token".to_owned(),
                    ..Default::default()
                })
                .await
                .unwrap();
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        ctx.events.on(move |_: ConfigChanged| {
            let _ = tx.send(());
            async {}
        });
        let ctrl = CtrlComponent::new(ctx.clone());
        let unenroll = |name: &str| {
            ctrl.domain_unenroll(Request::new(Domain {
                name: name.to_owned(),
                ..Default::default()
            }))
        };

        assert_eq!(
            unenroll("managed").await.unwrap_err().code(),
            Code::FailedPrecondition
        );
        assert_eq!(
            unenroll("missing").await.unwrap_err().code(),
            Code::NotFound
        );
        unenroll("left").await.unwrap();

        let domains = ctx.domains.domains().await;
        assert!(!domains.iter().any(|d| d.cfg.domain == "left"));
        assert!(domains.iter().any(|d| d.cfg.domain == "managed"));
        rx.recv().await.unwrap();
    }
}
