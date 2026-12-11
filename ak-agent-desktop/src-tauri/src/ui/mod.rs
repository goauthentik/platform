use eyre::Result;
use tauri::{Manager as _, WebviewUrl, WebviewWindowBuilder};

pub(crate) const WINDOW_LABEL: &str = "main";
#[cfg(debug_assertions)]
pub(crate) const WINDOW_TITLE: &str = "authentik Agent (Dev)";
#[cfg(not(debug_assertions))]
pub(crate) const WINDOW_TITLE: &str = "authentik Agent";

// WKWebView doesn't paint while hidden, so its first frame after showing is blank;
// match the page background (--ak-global--color--surface--muted) to hide that.
const LIGHT_BG: tauri::window::Color = tauri::window::Color(240, 240, 240, 255);
const DARK_BG: tauri::window::Color = tauri::window::Color(15, 18, 20, 255);

#[cfg(target_os = "macos")]
pub(crate) mod macos;

pub(crate) fn hide_to_tray(app: &tauri::AppHandle) -> Result<()> {
    if let Some(win) = app.get_webview_window(WINDOW_LABEL) {
        win.hide()?;
    }
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory)?;
    Ok(())
}

pub(crate) fn show_main(app: &tauri::AppHandle) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        app.set_activation_policy(tauri::ActivationPolicy::Regular)?;
        app.show()?;
    }
    if let Some(win) = app.get_webview_window(WINDOW_LABEL) {
        win.show()?;
        win.set_focus()?;
        return Ok(());
    }
    // Created hidden; the frontend shows it once the DOM is rendered.
    let b = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::default())
        .title(WINDOW_TITLE)
        .inner_size(1376.0, 850.0)
        .visible(false)
        // Must be set at build time: on macOS this is what stops the webview drawing
        // its own (white) background; the window color underneath is adjusted below.
        .background_color(LIGHT_BG);
    #[cfg(target_os = "macos")]
    let b = b
        .hidden_title(true)
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .traffic_light_position(tauri::LogicalPosition::new(16_i32, 28_i32));
    let win = b.build()?;
    if win.theme()? == tauri::Theme::Dark {
        win.set_background_color(Some(DARK_BG))?;
    }
    Ok(())
}
