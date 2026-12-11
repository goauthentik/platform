use ak_agent::{Agent, config::Settings};

use super::Result;

#[derive(serde::Serialize)]
pub(crate) struct SettingsResponse {
    /// What the user set in their config file.
    user: Settings,
    /// What the administrator's policy sets; these values can't be changed.
    policy: Settings,
    /// The user's settings with the policy applied.
    effective: Settings,
}

#[tauri::command]
pub(crate) async fn get_settings(state: tauri::State<'_, Agent>) -> Result<SettingsResponse> {
    let user = state.cfg.read().await.settings.clone();
    Ok(SettingsResponse {
        effective: user.effective(),
        policy: Settings::policy().clone(),
        user,
    })
}

/// Replaces the user's settings. The policy still applies on top of them.
#[tauri::command]
pub(crate) async fn set_settings(settings: Settings, state: tauri::State<'_, Agent>) -> Result<()> {
    state.cfg.write().await.settings = settings;
    state.cfg.save().await.map_err(|e| e.to_string())
}
