use eyre::Result;
use tauri::{Manager as _, WebviewUrl, WebviewWindowBuilder};

pub(crate) const WINDOW_LABEL: &str = "main";
#[cfg(debug_assertions)]
pub(crate) const WINDOW_TITLE: &str = "authentik Agent (Dev)";
#[cfg(not(debug_assertions))]
pub(crate) const WINDOW_TITLE: &str = "authentik Agent";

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
    let win = if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
        w
    } else {
        let b = WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::default())
            .title(WINDOW_TITLE)
            .inner_size(1376.0, 850.0);
        #[cfg(target_os = "macos")]
        let b = b
            .hidden_title(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .traffic_light_position(tauri::LogicalPosition::new(16_i32, 28_i32));
        b.build()?
    };
    win.show()?;
    win.set_focus()?;
    Ok(())
}
