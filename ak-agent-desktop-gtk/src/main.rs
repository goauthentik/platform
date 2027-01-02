//! authentik Agent for Linux desktops, drawn with GTK 4 and libadwaita.
//!
//! The agent itself runs on a tokio runtime next to GTK's main loop; see [`rt`].

// GTK objects live on the main thread, so the UI's futures run there and needn't be `Send`.
#![expect(clippy::future_not_send, reason = "GTK futures run on the main thread")]

use ak_meta::full_version;
use ak_platform::{log::LogBuilder, string::PlatformString};
use gtk::{gio, glib};

mod app;
mod ctx;
mod notify;
mod pages;
mod profile_setup;
mod rt;
mod tray;
mod widgets;
mod window;

#[cfg(debug_assertions)]
pub(crate) const APP_ID: &str = "io.goauthentik.platform.Agent.Devel";
#[cfg(not(debug_assertions))]
pub(crate) const APP_ID: &str = "io.goauthentik.platform.Agent";

#[cfg(debug_assertions)]
pub(crate) const WINDOW_TITLE: &str = "authentik Agent (Dev)";
#[cfg(not(debug_assertions))]
pub(crate) const WINDOW_TITLE: &str = "authentik Agent";

/// Where the compiled resources live, the same for dev builds whose app ID differs.
pub(crate) const RESOURCE_PATH: &str = "/io/goauthentik/platform/Agent";

fn main() -> glib::ExitCode {
    let mut opts = ak_meta::sentry_options();
    opts.auto_session_tracking = true;
    let _guard = ak_meta::sentry_init("ak-agent-desktop", opts);
    LogBuilder::new(PlatformString::new().with_linux("ak-agent"))
        .with_default_filters()
        .enable();
    tracing::trace!("authentik Agent Desktop (GTK) v{}", full_version());

    if let Err(e) = gio::resources_register_include!("resources.gresource") {
        tracing::error!("failed to register resources: {e}");
        return glib::ExitCode::FAILURE;
    }

    // Own runtime so its threads get a recognisable name.
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .thread_name("ak-agent-desktop")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!("failed to start tokio: {e:?}");
            return glib::ExitCode::FAILURE;
        }
    };
    rt::Bg::init(runtime.handle().clone());

    app::App::run()
}
