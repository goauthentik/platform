use std::sync::Arc;

use ak_platform::paths::SysdSocketID;
use eyre::Result;
use tokio_util::sync::CancellationToken;

pub use crate::context::{ComponentRegistry, SysdContext};

pub mod agent_starter;
pub mod auth;
pub mod ctrl;
pub mod device;
pub mod directory;
#[cfg(any(target_os = "linux", windows, test))]
pub mod handoff;
pub mod ping;
pub mod session;

/// Unified component lifecycle + gRPC-registration contract
///
/// `id`/`register` are `Self: Sized` — called once at construction time on
/// the concrete type, before it's erased into `Arc<dyn Component>` for
/// generic start/stop/restart iteration.
#[tonic::async_trait]
pub trait Component: Send + Sync {
    fn id() -> &'static str
    where
        Self: Sized;

    /// Starts the component's background work. `cancel` is cancelled when the
    /// component is restarted (config change) or sysd shuts down, so loops
    /// spawned here must exit on it.
    async fn start(&self, _cancel: CancellationToken) -> Result<()> {
        Ok(())
    }
    async fn stop(&self) -> Result<()> {
        Ok(())
    }

    /// Plugs this component's generated gRPC server(s) into the shared
    /// per-socket route builder.
    fn register(self: Arc<Self>, _socket: SysdSocketID, _routes: &mut tonic::service::RoutesBuilder)
    where
        Self: Sized,
    {
    }
}
