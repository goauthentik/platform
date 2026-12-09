//! The system dialog, or authentik's own prompt showing the requesting app.

use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use ak_macos_touchid::{AccessRequest, authenticate_with_touchid};
use eyre::{Result, WrapErr};

use crate::sys::AuthorizationRequest;

mod system;

/// Pause between two prompts; Touch ID in the next one stalls if it opens right away.
const PROMPT_GAP: Duration = Duration::from_millis(600);

/// When the last custom prompt closed.
static LAST_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);

pub async fn prompt(req: AuthorizationRequest) -> Result<bool> {
    if !req.custom_prompt {
        return system::prompt(req.msg.for_current()).await;
    }
    let mut caller = req.caller;
    // Swift resolves the icon from the bundle itself, like Finder does.
    if let Some(app) = caller.app.as_mut() {
        app.icon = None;
    }
    let app = caller.app.as_ref();
    let ar = AccessRequest {
        title: "authentik Access Request".to_owned(),
        reason: req.msg.for_current(),
        requesting_app: app
            .map(|a| a.name.clone())
            .or_else(|| caller.chain.first().map(|p| p.name.clone()))
            .unwrap_or_default(),
        app_bundle: app.map(|a| a.path.clone()),
        command: caller
            .user_command()
            .map(|p| p.cmdline.clone())
            .unwrap_or_default(),
        caller_json: serde_json::to_string(&caller).unwrap_or_default(),
        ..Default::default()
    };
    // Blocks until the prompt is answered.
    tokio::task::spawn_blocking(move || {
        let since_last = LAST_CLOSED
            .lock()
            .ok()
            .and_then(|l| l.map(|t| t.elapsed()));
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
