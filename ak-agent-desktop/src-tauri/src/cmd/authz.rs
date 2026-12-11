use ak_agent::Agent;
use ak_platform::string::PlatformString;
use ak_platform_authz::{
    AuthRecord, Caller, Operation,
    sys::{self, AuthorizationRequest},
};

use super::Result;

#[tauri::command]
pub(crate) fn recent_authorizations() -> Vec<AuthRecord> {
    ak_platform_authz::history()
}

/// Shows the authorization prompt as configured, without granting anything. True if approved.
#[tauri::command]
pub(crate) async fn test_prompt(state: tauri::State<'_, Agent>) -> Result<bool> {
    let custom_prompt = state
        .cfg
        .read()
        .await
        .settings
        .effective()
        .experimental
        .custom_prompt
        .unwrap_or(false);
    let active = state.cfg.read().await.active_profile.clone();
    let account = state.prompt_account(&active).await;
    // This app is the caller, so the prompt shows it like any other.
    let caller = tokio::task::spawn_blocking(|| Caller::from_pid(std::process::id()))
        .await
        .map_err(|e| e.to_string())?;
    sys::prompt(AuthorizationRequest {
        // Reads as "authentik Agent wants to read your authentik account info".
        operation: Operation::WhoAmI,
        msg: PlatformString::new_with_default("show a test authorization prompt"),
        caller,
        target: String::new(),
        account,
        custom_prompt,
        details: Vec::new(),
        note: None,
    })
    .await
    .map_err(|e| e.to_string())
}
