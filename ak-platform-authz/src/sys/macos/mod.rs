//! The system dialog, or authentik's own prompt showing the requesting app.

use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use ak_platform_authz_macos::{AccessRequest, authenticate_with_touchid};
use eyre::{Result, WrapErr as _};

use crate::sys::{AuthorizationRequest, custom::CustomPrompt};

mod system;

/// Pause between two prompts; Touch ID in the next one stalls if it opens right away.
const PROMPT_GAP: Duration = Duration::from_millis(600);

/// When the last custom prompt closed.
static LAST_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);

pub async fn prompt(req: AuthorizationRequest) -> Result<bool> {
    if !req.custom_prompt {
        return system::prompt(req.msg.for_current()).await;
    }
    let reason = req.msg.clone().for_current();
    let mut prompt = CustomPrompt::from(req);
    // Swift resolves the icon from the bundle itself, like Finder does.
    if let Some(app) = prompt.caller.app.as_mut() {
        app.icon = None;
    }
    let ar = AccessRequest {
        title: prompt.title,
        message: prompt.message,
        reason,
        requesting_app: prompt.requesting_app,
        app_bundle: prompt.caller.app.as_ref().map(|a| a.path.clone()),
        authentik_host: prompt.authentik_host,
        username: prompt.username,
        profile_name: prompt.profile_name,
        command: prompt.command,
        caller_json: serde_json::to_string(&prompt.caller).unwrap_or_default(),
        details_json: serde_json::to_string(&prompt.details).unwrap_or_default(),
        note: prompt.note,
    };
    // Blocks until the prompt is answered.
    tokio::task::spawn_blocking(move || {
        let since_last = LAST_CLOSED.lock().ok().and_then(|l| l.map(|t| t.elapsed()));
        if let Some(wait) = since_last.and_then(|e| PROMPT_GAP.checked_sub(e)) {
            thread::sleep(wait);
        }
        let res = authenticate_with_touchid(ar);
        if let Ok(mut last) = LAST_CLOSED.lock() {
            *last = Some(Instant::now());
        }
        res
    })
    .await
    .wrap_err("authorization prompt panicked")
}
