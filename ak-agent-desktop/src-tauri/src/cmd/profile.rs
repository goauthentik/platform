use ak_agent::{Agent, config::ConfigV1Profile};
use ak_platform::{generated::agent_ctrl::Profile, setup};
use authentik_client::{apis::core_api::core_users_me_retrieve, models::SessionUser};
use tauri::Emitter as _;
use url::Url;

use super::Result;

#[derive(serde::Serialize)]
pub(crate) struct DesktopProfile {
    #[serde(flatten)]
    profile: Profile,
    /// Cached, so it's still shown when the session can't renew.
    avatar: String,
}

#[tauri::command]
pub(crate) async fn list_profiles(state: tauri::State<'_, Agent>) -> Result<Vec<DesktopProfile>> {
    let profiles = state.list_profiles().await;
    let cfg = state.cfg.read().await;
    Ok(profiles
        .into_iter()
        .map(|profile| DesktopProfile {
            avatar: cfg
                .profiles
                .get(&profile.name)
                .map_or_default(|p| p.avatar.clone()),
            profile,
        })
        .collect())
}

#[tauri::command]
pub(crate) async fn get_user_info(
    profile: String,
    state: tauri::State<'_, Agent>,
) -> Result<SessionUser> {
    let prof = state
        .cfg
        .read()
        .await
        .profiles
        .get(&profile)
        .cloned()
        .ok_or_else(|| "profile not found".to_owned())?;
    let cached_avatar = prof.avatar.clone();
    let me = core_users_me_retrieve(&prof.api_config().map_err(|e| e.to_string())?)
        .await
        .map_err(|e| e.to_string())?;
    if cached_avatar != me.user.avatar {
        if let Some(p) = state.cfg.write().await.profiles.get_mut(&profile) {
            p.avatar.clone_from(&me.user.avatar);
        }
        if let Err(e) = state.cfg.save().await {
            tracing::warn!(profile, "failed to cache avatar: {e:?}");
        }
    }
    Ok(me)
}

#[tauri::command]
pub(crate) async fn active_profile(state: tauri::State<'_, Agent>) -> Result<String> {
    Ok(state.cfg.read().await.active_profile.clone())
}

#[tauri::command]
pub(crate) async fn setup_profile(
    app: tauri::AppHandle,
    state: tauri::State<'_, Agent>,
    name: String,
    authentik_url: String,
    client_id: String,
    app_slug: String,
) -> Result<()> {
    device_flow(&app, &state, &name, authentik_url, client_id, app_slug).await
}

/// Sign in again with an existing profile's settings, e.g. after its refresh token expired.
#[tauri::command]
pub(crate) async fn reauth_profile(
    app: tauri::AppHandle,
    state: tauri::State<'_, Agent>,
    name: String,
) -> Result<()> {
    let prof = state
        .cfg
        .read()
        .await
        .profiles
        .get(&name)
        .cloned()
        .ok_or_else(|| "profile not found".to_owned())?;
    device_flow(
        &app,
        &state,
        &name,
        prof.authentik_url,
        prof.client_id,
        prof.app_slug,
    )
    .await
}

async fn device_flow(
    app: &tauri::AppHandle,
    agent: &Agent,
    name: &str,
    authentik_url: String,
    client_id: String,
    app_slug: String,
) -> Result<()> {
    // Checked again when saving; this only spares a login that can't be saved.
    let rules = agent.settings().await.profile_management;
    rules.check_url(&authentik_url).map_err(|e| e.to_string())?;
    let prof = setup::setup(
        setup::Options {
            authentik_url: Url::parse(&authentik_url)
                .map_err(|e| format!("invalid authentik URL: {e}"))?,
            app_slug: app_slug.clone(),
            client_id: client_id.clone(),
            user_agent: ak_meta::user_agent(),
            require_dpop: rules.require_dpop.unwrap_or(false),
        },
        // Frontend opens the URL and shows it as a fallback link.
        |url| Ok(app.emit("ak-setup-url", url.to_string())?),
    )
    .await
    .map_err(|e| format!("device flow setup failed: {e:#}"))?;
    let (Some(at), Some(rt)) = (prof.access_token, prof.refresh_token) else {
        return Err("device flow setup did not return access/refresh token".to_owned());
    };
    agent
        .setup_profile(
            name,
            ConfigV1Profile::from_tokens(
                authentik_url,
                app_slug,
                client_id,
                at,
                rt,
                prof.dpop_private_key_pem.unwrap_or_default(),
            ),
        )
        .await
        .map_err(|e| format!("failed to save profile: {e:#}"))
}

#[tauri::command]
pub(crate) async fn delete_profile(state: tauri::State<'_, Agent>, name: String) -> Result<()> {
    state
        .delete_profile(&name)
        .await
        .map_err(|e| format!("failed to delete profile: {e:#}"))
}
