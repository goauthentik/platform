use ak_agent::{
    Agent,
    ssh::txn::SshAccessDenied,
    token::{global::ProfilesReconciled, profile::ProfileReauthRequired},
};
use eyre::Result;
use tauri::{
    App, AppHandle, Emitter as _, Manager as _, Wry,
    menu::{CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder},
    tray::TrayIconBuilder,
};
use tauri_plugin_deep_link::DeepLinkExt as _;
use tauri_plugin_notification::NotificationExt as _;
use tokio::sync::Mutex;

use crate::{deep_link, ui};

/// The tray menu, updated in place because Linux can't replace it once set.
struct TrayMenu {
    /// Locked for a whole refresh, so concurrent ones can't interleave.
    menu: Mutex<Menu<Wry>>,
}

impl TrayMenu {
    /// After the open item, the first separator and the profiles header.
    const PROFILE_POSITION: usize = 3;
    const PROFILE_PREFIX: &str = "tray_profile:";

    async fn refresh_profiles(&self, app: &AppHandle) -> Result<()> {
        let menu = self.menu.lock().await;
        let (mut names, active) = {
            let agent = app.state::<Agent>();
            let cfg = agent.cfg.read().await;
            (
                cfg.profiles.keys().cloned().collect::<Vec<_>>(),
                cfg.active_profile.clone(),
            )
        };
        names.sort();

        for item in menu.items()? {
            if item.id().as_ref().starts_with(Self::PROFILE_PREFIX) {
                menu.remove(&item)?;
            }
        }
        if names.is_empty() {
            let item = MenuItemBuilder::with_id(Self::PROFILE_PREFIX, "No profiles")
                .enabled(false)
                .build(app)?;
            menu.insert(&item, Self::PROFILE_POSITION)?;
        }
        for (position, name) in (Self::PROFILE_POSITION..).zip(&names) {
            let item = CheckMenuItemBuilder::with_id(
                format!("{}{name}", Self::PROFILE_PREFIX),
                // `&` marks a mnemonic in menu text.
                name.replace('&', "&&"),
            )
            .checked(*name == active)
            .build(app)?;
            menu.insert(&item, position)?;
        }
        Ok(())
    }
}

pub(crate) fn setup_deeplink(app: &App) -> Result<()> {
    // The scheme is registered by the installers, not at runtime.
    for url in app.deep_link().get_current()?.unwrap_or_default() {
        deep_link::handle(app.handle(), &url)?;
    }
    let deep_link_handle = app.handle().clone();
    app.deep_link().on_open_url(move |e| {
        for url in e.urls() {
            deep_link::handle(&deep_link_handle, &url).unwrap_or_else(|e| {
                tracing::warn!("failed to handle URL: {e:?}");
            });
        }
    });
    Ok(())
}

pub(crate) fn setup_tray(app: &App) -> Result<()> {
    // GNOME and Unity draw tray icons on a dark panel as white symbolic icons;
    // the colored app icon stands out there.
    #[cfg(target_os = "linux")]
    let icon = tauri::include_image!("icons/tray-linux.png");
    #[cfg(not(target_os = "linux"))]
    let icon =
        eyre::ContextCompat::context(app.default_window_icon(), "failed to get window icon")?
            .clone();

    let open_item =
        MenuItemBuilder::with_id("tray_open", format!("Open {}", ui::WINDOW_TITLE)).build(app)?;
    let profiles_header = MenuItemBuilder::new("Active profile")
        .enabled(false)
        .build(app)?;
    let quit_item = MenuItemBuilder::with_id("tray_quit", "Quit").build(app)?;

    let menu = MenuBuilder::new(app)
        .item(&open_item)
        .separator()
        .item(&profiles_header)
        .separator()
        .item(&quit_item)
        .build()?;
    TrayIconBuilder::new()
        .icon(icon)
        .icon_as_template(true)
        .menu(&menu)
        .on_menu_event(|app, event| {
            if event.id() == "tray_open" {
                ui::show_main(app).unwrap_or_else(|e| {
                    tracing::warn!("failed to open window: {e:?}");
                });
            } else if event.id() == "tray_quit" {
                app.exit(0);
            } else if let Some(name) = event.id().as_ref().strip_prefix(TrayMenu::PROFILE_PREFIX) {
                let app = app.clone();
                let name = name.to_owned();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = app.state::<Agent>().switch_profile(&name).await {
                        tracing::warn!("failed to switch profile: {e:?}");
                    }
                    // Clicking toggles the checkmark, even if the switch failed.
                    if let Err(e) = app.state::<TrayMenu>().refresh_profiles(&app).await {
                        tracing::warn!("failed to refresh tray profiles: {e:?}");
                    }
                });
            }
        })
        .build(app)?;

    app.manage(TrayMenu {
        menu: Mutex::new(menu),
    });
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = handle.state::<TrayMenu>().refresh_profiles(&handle).await {
            tracing::warn!("failed to refresh tray profiles: {e:?}");
        }
    });
    Ok(())
}

pub(crate) fn setup_agent(app: &App, agent: Agent) {
    let handle = app.handle().clone();
    // Reconciled, not config reload: the UI must not refresh before new profiles' managers exist.
    agent.bus.on(move |_: ProfilesReconciled| {
        let handle = handle.clone();
        async move {
            let visible = handle
                .get_webview_window(ui::WINDOW_LABEL)
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false);
            if visible && let Err(e) = handle.emit("ak-config-reloaded", ()) {
                tracing::warn!("failed to emit config reload event: {e}");
            }
            if let Err(e) = handle.state::<TrayMenu>().refresh_profiles(&handle).await {
                tracing::warn!("failed to refresh tray profiles: {e:?}");
            }
        }
    });
    let handle = app.handle().clone();
    agent.bus.on(move |e: ProfileReauthRequired| {
        let (title, body) = e.notification();
        let res = handle
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
        // Shows the reauth banner if the window is open.
        let emitted = handle.emit("ak-config-reloaded", ());
        async move {
            if let Err(e) = res {
                tracing::warn!("failed to show notification: {e}");
            }
            if let Err(e) = emitted {
                tracing::warn!("failed to emit config reload event: {e}");
            }
        }
    });
    let handle = app.handle().clone();
    agent.bus.on(move |e: SshAccessDenied| {
        let (title, body) = e.notification();
        let res = handle
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show();
        async move {
            if let Err(e) = res {
                tracing::warn!("failed to show notification: {e}");
            }
        }
    });
    tauri::async_runtime::spawn(async move {
        if let Err(e) = agent.start().await {
            tracing::error!("agent exited with error: {e}");
        }
    });
}
