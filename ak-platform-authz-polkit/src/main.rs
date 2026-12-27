//! authentik's own authorization prompt for Linux, the counterpart of the Touch ID prompt in
//! `ak-platform-authz-macos`.
//!
//! ak-agent starts it for a single prompt and sends a [`PromptRequest`] on stdin. It registers
//! as polkit authentication agent for just the ak-agent process, so the desktop's own agent
//! keeps serving everything else, and quits when ak-agent closes stdin.
//!
//! It handles the user's password, so unlike the other binaries it doesn't report to Sentry.

use std::{
    io::{Read as _, Write as _, stdin, stdout},
    thread,
};

use ak_platform::{log::LogBuilder, string::PlatformString};
use ak_platform_authz::sys::linux::{PROMPT_AGENT_READY, PromptRequest};
use eyre::{Result, WrapErr as _};
use gtk::{gdk, gio, glib};

use crate::agent::Agent;

mod agent;
mod authentication;
mod session;
mod window;

/// Also the name of the desktop file, which gives the window its icon.
const APP_ID: &str = "io.goauthentik.platform.Prompt";
const RESOURCE_PATH: &str = "/io/goauthentik/platform/Prompt";

fn main() -> Result<()> {
    LogBuilder::new(PlatformString::new().with_linux("ak-agent"))
        .with_default_filters()
        .enable();

    let mut line = String::new();
    stdin()
        .read_line(&mut line)
        .wrap_err("failed to read the request")?;
    let request: PromptRequest = serde_json::from_str(&line).wrap_err("invalid request")?;

    // GTK takes the window's app ID from it.
    glib::set_prgname(Some(APP_ID));
    adw::init().wrap_err("failed to open the display")?;
    gio::resources_register_include!("resources.gresource")?;
    if let Some(display) = gdk::Display::default() {
        let css = gtk::CssProvider::new();
        css.load_from_resource(&format!("{RESOURCE_PATH}/style.css"));
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk::IconTheme::for_display(&display).add_resource_path(&format!("{RESOURCE_PATH}/icons"));
    }

    let main_loop = glib::MainLoop::new(None, false);
    let _registration = Agent::register(request)?;
    writeln!(stdout(), "{PROMPT_AGENT_READY}")?;

    let quit = main_loop.clone();
    thread::spawn(move || {
        // Blocks until ak-agent closes its end or is gone.
        let _ = stdin().read_to_end(&mut Vec::new());
        // From inside the loop: quitting before it runs would have no effect.
        glib::idle_add_once(move || quit.quit());
    });
    main_loop.run();
    Ok(())
}
