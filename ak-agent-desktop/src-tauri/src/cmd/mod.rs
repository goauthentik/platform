use ak_agent::{
    Agent,
    agent::ProfileView,
    config::{Settings, SettingsView},
    ssh::status::{SshConfig, SshStatusResponse},
};
use ak_platform::{
    client::domain::{self, Domain},
    version::Versions,
};
use ak_platform_authz::AuthRecord;
use authentik_client::models::SessionUser;
use tauri::{AppHandle, Emitter as _, State};
use url::Url;

pub(crate) mod page;

pub(crate) type Result<T> = std::result::Result<T, String>;

#[expect(clippy::needless_pass_by_value, reason = "used with map_err")]
pub(crate) fn err(e: eyre::Report) -> String {
    format!("{e:#}")
}

/// The device flow's URL; the frontend opens it and shows it as a fallback link.
fn emit_setup_url(app: &AppHandle) -> impl FnOnce(Url) -> eyre::Result<()> {
    move |url| Ok(app.emit("ak-setup-url", url.to_string())?)
}

#[tauri::command]
pub(crate) fn recent_authorizations() -> Vec<AuthRecord> {
    ak_platform_authz::history()
}

#[tauri::command]
pub(crate) async fn test_prompt(state: State<'_, Agent>) -> Result<bool> {
    state.test_prompt().await.map_err(err)
}

#[tauri::command]
pub(crate) async fn list_domains() -> Result<Vec<Domain>> {
    domain::list().await.map_err(err)
}

#[tauri::command]
pub(crate) async fn join_domain(name: String, authentik_url: String, token: String) -> Result<()> {
    domain::join(name, authentik_url, token).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn leave_domain(name: String) -> Result<()> {
    domain::leave(name).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn get_user_info(profile: String, state: State<'_, Agent>) -> Result<SessionUser> {
    state.user_info(&profile).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn list_profiles(state: State<'_, Agent>) -> Result<Vec<ProfileView>> {
    Ok(state.profile_views().await)
}

#[tauri::command]
pub(crate) async fn active_profile(state: State<'_, Agent>) -> Result<String> {
    Ok(state.cfg.read().await.active_profile.clone())
}

#[tauri::command]
pub(crate) async fn switch_profile(state: State<'_, Agent>, name: String) -> Result<()> {
    state.switch_profile(&name).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn setup_profile(
    app: AppHandle,
    state: State<'_, Agent>,
    name: String,
    authentik_url: String,
    client_id: String,
    app_slug: String,
) -> Result<()> {
    state
        .login(
            &name,
            authentik_url,
            client_id,
            app_slug,
            emit_setup_url(&app),
        )
        .await
        .map_err(err)
}

#[tauri::command]
pub(crate) async fn reauth_profile(
    app: AppHandle,
    state: State<'_, Agent>,
    name: String,
) -> Result<()> {
    state.reauth(&name, emit_setup_url(&app)).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn delete_profile(state: State<'_, Agent>, name: String) -> Result<()> {
    state
        .delete_profile(&name)
        .await
        .map_err(|e| format!("failed to delete profile: {e:#}"))
}

#[tauri::command]
pub(crate) async fn get_settings(state: State<'_, Agent>) -> Result<SettingsView> {
    Ok(state.settings_view().await)
}

#[tauri::command]
pub(crate) async fn set_settings(settings: Settings, state: State<'_, Agent>) -> Result<()> {
    state.set_settings(settings).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn get_ssh_config(state: State<'_, Agent>) -> Result<SshConfig> {
    ak_agent::ssh::status::config(&state).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn get_ssh_status(state: State<'_, Agent>) -> Result<SshStatusResponse> {
    ak_agent::ssh::status::status(&state).await.map_err(err)
}

#[tauri::command]
pub(crate) async fn get_versions(state: State<'_, Agent>) -> Result<Versions> {
    let update_check = state
        .settings()
        .await
        .telemetry
        .update_check
        .unwrap_or(true);
    Ok(ak_platform::version::versions(update_check).await)
}

#[tauri::command]
pub(crate) async fn diagnostics(state: State<'_, Agent>) -> Result<ak_agent::diagnostics::Report> {
    Ok(ak_agent::diagnostics::Report::gather(&state).await)
}

/// Recent log lines of authentik's components, plus the OS's related ones with `system`.
#[tauri::command]
pub(crate) async fn diagnostic_logs(system: bool) -> Result<String> {
    ak_agent::diagnostics::logs(system).await.map_err(err)
}

/// Registers the app with `LaunchServices` again, the fix the associated domain check offers.
#[tauri::command]
pub(crate) async fn reregister_app() -> Result<()> {
    #[cfg(target_os = "macos")]
    return ak_agent::diagnostics::reregister_app().await.map_err(err);
    #[cfg(not(target_os = "macos"))]
    Err("Only needed on macOS.".to_owned())
}
