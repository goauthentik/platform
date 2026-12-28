//! Runs the agent's async work on tokio and hands the results back to GTK's main loop.

use std::sync::OnceLock;

use tokio::runtime::Handle;

static HANDLE: OnceLock<Handle> = OnceLock::new();

/// The tokio runtime the agent lives on.
pub(crate) struct Bg;

impl Bg {
    pub(crate) fn init(handle: Handle) {
        let _ = HANDLE.set(handle);
    }

    #[expect(clippy::expect_used, reason = "set in main before GTK starts")]
    pub(crate) fn handle() -> &'static Handle {
        HANDLE.get().expect("tokio runtime not initialized")
    }

    /// Runs `fut` on tokio; await it from a `glib::spawn_future_local` task.
    pub(crate) async fn run<F, T>(fut: F) -> T
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        match Self::handle().spawn(fut).await {
            Ok(v) => v,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }
}
