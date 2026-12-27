//! The `WinUI` 3 desktop app.

use ak_meta::full_version;
use ak_platform::{log::LogBuilder, string::PlatformString};
use eyre::Result;
use windows_reactor::App;

mod app;
mod bridge;
mod pages;
mod platform;
mod style;
mod window;

pub(crate) fn run() {
    let mut opts = ak_meta::sentry_options();
    opts.auto_session_tracking = true;
    let _guard = ak_meta::sentry_init("ak-agent-desktop", opts);
    LogBuilder::new(
        PlatformString::new()
            .with_windows("authentik User Service")
            .with_linux("ak-agent"),
    )
    .with_default_filters()
    .enable();
    tracing::trace!("authentik Agent Desktop v{}", full_version());

    if let Err(e) = start() {
        tracing::error!("Failed to start: {e:?}");
    }
}

fn start() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A second launch, e.g. from a deep link, hands its arguments to the running app and exits.
    if bridge::forward_to_running(&args) {
        return Ok(());
    }
    let icon = platform::icon_path()?;
    if let Err(e) = platform::register_app_id(&icon) {
        tracing::warn!("failed to register app id: {e:?}");
    }

    // Own runtime so its threads get a recognisable name.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .thread_name("ak-agent-desktop")
        .enable_all()
        .build()?;
    let agent = rt.block_on(ak_agent::agent::Agent::new())?;
    App::run_application::<app::AgentApp>(app::AppInput {
        agent,
        rt: rt.handle().clone(),
        icon,
        args,
    })
    .map_err(|e| eyre::eyre!("{e:?}"))?;
    Ok(())
}
