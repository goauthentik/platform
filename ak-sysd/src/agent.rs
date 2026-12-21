use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use ak_platform::{
    grpc::log::TraceLayer,
    net::server::{SocketPermMode, listen},
    paths::{SysdSocketID, sysd_socket_path, sysd_state_file},
    storage::cfgmgr::ConfigManager,
};
use eyre::Result;
use sentry_tower::{NewSentryLayer, SentryHttpLayer};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tonic::{service::RoutesBuilder, transport::Server};

#[cfg(target_os = "linux")]
use crate::components::directory::DirectoryComponent;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::components::{handoff::HandoffComponent, session::SessionComponent};
use crate::{
    cfg::domain::DomainManager,
    components::{
        Component,
        agent_starter::AgentStarterComponent,
        auth::AuthComponent,
        ctrl::{ConfigChanged, CtrlComponent},
        device::DeviceComponent,
        ping::PingComponent,
    },
    context::SysdContext,
    state::StateStore,
};

type Components = Arc<HashMap<String, Arc<dyn Component>>>;

pub struct Agent {
    ctx: SysdContext,
    components: Components,
    /// Cancels the background work of the current component run. Replaced on
    /// every restart; the lock also serializes restarts.
    run: Arc<tokio::sync::Mutex<CancellationToken>>,
    default_routes: RoutesBuilder,
    ctrl_routes: RoutesBuilder,
    /// Handles for tasks spawned by this `Agent` (config watcher, gRPC
    /// servers). Awaited in `stop()` so shutdown doesn't return until
    /// everything spawned has actually finished.
    background: Mutex<Vec<JoinHandle<()>>>,
}

impl Agent {
    pub async fn new(config_path: String) -> Result<Self> {
        let cancel = CancellationToken::new();
        let cfg = ConfigManager::<crate::cfg::Config>::new(config_path).await?;
        let domain_dir = cfg.read().await.domain_dir.clone();

        let state = Arc::new(StateStore::open(&sysd_state_file().for_current())?);
        let domains = DomainManager::new(domain_dir, Arc::clone(&state)).await?;

        let watch_handle = cfg.spawn_watch(cancel.clone());
        let ctx = SysdContext::new(cfg, domains, state, cancel)?;

        let mut default_routes = RoutesBuilder::default();
        let mut ctrl_routes = RoutesBuilder::default();
        let components =
            Self::register_platform_components(&ctx, &mut default_routes, &mut ctrl_routes);

        let run = Arc::new(tokio::sync::Mutex::new(ctx.cancel.child_token()));
        let ag = Self {
            ctx,
            components: Arc::new(components),
            run,
            default_routes,
            ctrl_routes,
            background: Mutex::new(vec![watch_handle]),
        };
        ag.watch_config_changes();
        Ok(ag)
    }

    /// Constructs and registers every component for the current platform,
    /// mirroring Go's per-GOOS lists in `pkg/agent_system/components_{darwin,linux,windows}.go`:
    /// darwin has no directory/session, windows has no directory, linux has everything.
    fn register_platform_components(
        ctx: &SysdContext,
        default_routes: &mut RoutesBuilder,
        ctrl_routes: &mut RoutesBuilder,
    ) -> HashMap<String, Arc<dyn Component>> {
        let mut components: HashMap<String, Arc<dyn Component>> = HashMap::new();

        macro_rules! register {
            ($ty:ty) => {{
                let comp = Arc::new(<$ty>::new(ctx.clone()));
                ctx.registry.insert(<$ty>::id(), Arc::clone(&comp));
                Arc::clone(&comp).register(SysdSocketID::Default, default_routes);
                Arc::clone(&comp).register(SysdSocketID::CTRL, ctrl_routes);

                components.insert(<$ty>::id().to_string(), comp);
            }};
        }

        register!(AgentStarterComponent);
        register!(AuthComponent);
        register!(DeviceComponent);
        register!(PingComponent);
        #[cfg(target_os = "linux")]
        register!(DirectoryComponent);
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        register!(SessionComponent);
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        register!(HandoffComponent);
        register!(CtrlComponent);

        components
    }

    fn watch_config_changes(&self) {
        let bus_ctx = self.ctx.clone();
        let components = Arc::clone(&self.components);
        let run = Arc::clone(&self.run);
        self.ctx.events.on(move |_: ConfigChanged| {
            let ctx = bus_ctx.clone();
            let components = Arc::clone(&components);
            let run = Arc::clone(&run);
            async move {
                tracing::info!("domain config changed, restarting components");
                let mut run = run.lock().await;
                // Stop the previous run's loops, otherwise each restart adds
                // another checkin/fetch loop next to the old ones.
                run.cancel();
                Self::stop_components(&components).await;
                if let Err(e) = ctx.domains.load_all().await {
                    tracing::warn!("failed to reload domains: {e:?}");
                }
                *run = ctx.cancel.child_token();
                Self::start_components(&components, &run).await;
                drop(run);
                // Mirror Agent::start()'s post-startup healthcheck: load_all()
                // only pre-seeds `remote` from the on-disk cache, which is empty
                // for a newly-joined domain, so interactive-auth/ssh-cert checks
                // that depend on `remote` would otherwise stay broken until the
                // next full daemon restart.
                ctx.domains.healthcheck_all().await;
            }
        });
    }

    fn serve(&self, socket: SysdSocketID, perm: SocketPermMode, routes: RoutesBuilder) {
        let cancel = self.ctx.cancel.clone();
        let handle = tokio::spawn(async move {
            let listener = match listen(sysd_socket_path(socket), perm).await {
                Ok(l) => l,
                Err(e) => {
                    tracing::error!("failed to listen on socket: {e:?}");
                    return;
                }
            };
            let result = Server::builder()
                .layer(NewSentryLayer::new_from_top())
                .layer(SentryHttpLayer::new().enable_transaction())
                .layer(TraceLayer::new())
                .add_routes(routes.routes())
                .serve_with_incoming_shutdown(listener, cancel.cancelled_owned())
                .await;
            if let Err(e) = result {
                tracing::error!("socket server exited: {e:?}");
            }
        });
        self.background
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(handle);
    }

    #[cfg(windows)]
    pub fn events(&self) -> ak_platform::events::EventBus {
        self.ctx.events.clone()
    }

    pub async fn start(&self) -> Result<()> {
        Self::start_components(&self.components, &*self.run.lock().await).await;
        self.ctx.domains.healthcheck_all().await;

        self.serve(
            SysdSocketID::Default,
            SocketPermMode::Everyone,
            self.default_routes.clone(),
        );
        // Open to everyone: calls that change the machine check for an administrator
        // or an elevated connection themselves, see `components::ctrl::elevate`.
        self.serve(
            SysdSocketID::CTRL,
            SocketPermMode::Everyone,
            self.ctrl_routes.clone(),
        );

        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        self.ctx.cancel.cancel();
        Self::stop_components(&self.components).await;

        // Wait for every task this Agent spawned (config watcher, gRPC
        // servers) to actually finish, so shutdown doesn't return until
        // they're really gone.
        let handles: Vec<_> =
            std::mem::take(&mut *self.background.lock().unwrap_or_else(|e| e.into_inner()));
        for h in handles {
            if let Err(e) = h.await {
                tracing::warn!("background task panicked: {e:?}");
            }
        }
        Ok(())
    }

    async fn start_components(components: &Components, cancel: &CancellationToken) {
        for (id, c) in components.iter() {
            tracing::info!(component = id, "starting component");
            if let Err(e) = c.start(cancel.clone()).await {
                tracing::warn!("component failed to start: {e:?}");
            }
        }
    }

    async fn stop_components(components: &Components) {
        for (id, c) in components.iter() {
            tracing::info!(component = id, "stopping component");
            if let Err(e) = c.stop().await {
                tracing::warn!("component failed to stop: {e:?}");
            }
        }
    }
}
