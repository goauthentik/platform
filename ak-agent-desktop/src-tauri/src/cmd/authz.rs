use ak_agent::{Agent, config::Settings};
use ak_platform_authz::AuthRecord;

use super::Result;

#[tauri::command]
pub fn recent_authorizations() -> Vec<AuthRecord> {
    ak_platform_authz::history()
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSettings {
    /// authentik's own prompt instead of the system dialog (macOS only).
    pub custom_prompt: bool,
    /// Set by the administrator's policy.
    pub locked: bool,
}

#[tauri::command]
pub async fn get_prompt_settings(state: tauri::State<'_, Agent>) -> Result<PromptSettings> {
    let settings = state.cfg.read().await.settings.effective();
    Ok(PromptSettings {
        custom_prompt: settings.authorization.custom_prompt.unwrap_or(false),
        locked: Settings::policy().authorization.custom_prompt.is_some(),
    })
}

#[tauri::command]
pub async fn set_custom_prompt(enabled: bool, state: tauri::State<'_, Agent>) -> Result<()> {
    if Settings::policy().authorization.custom_prompt.is_some() {
        return Err("the prompt style is managed by your administrator".to_owned());
    }
    // Off is the default, so it's left unset rather than written.
    state.cfg.write().await.settings.authorization.custom_prompt = enabled.then_some(true);
    state.cfg.save().await.map_err(|e| e.to_string())
}
