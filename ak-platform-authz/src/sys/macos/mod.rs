//! The system dialog, or authentik's own prompt showing the requesting app.

use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use ak_macos_touchid::{AccessRequest, authenticate_with_touchid};
use eyre::{Result, WrapErr};

use crate::{Operation, sys::AuthorizationRequest};

mod system;

/// Pause between two prompts; Touch ID in the next one stalls if it opens right away.
const PROMPT_GAP: Duration = Duration::from_millis(600);

/// When the last custom prompt closed.
static LAST_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);

/// The prompt's question and the sentence below it.
fn wording(operation: Operation, app: &str, target: &str) -> (String, String) {
    let (title, message) = match operation {
        Operation::WhoAmI => (
            "Allow access to your account info?",
            format!("{app} wants to read your authentik account info."),
        ),
        Operation::CurrentToken => (
            "Allow access to your session?",
            format!("{app} wants to use your authentik session."),
        ),
        // The target is the host's public key, not a name; the command shows the host.
        Operation::SshLogin => (
            "Allow SSH sign-in?",
            format!("{app} wants to use your authentik account to sign in to an SSH host."),
        ),
        Operation::TokenExchange => (
            "Allow sign-in?",
            format!("{app} wants to use your authentik account to sign in to {target}."),
        ),
        // A service the caller names, e.g. "sudo on host": approving it isn't a sign-in.
        Operation::Authorize => {
            return (
                format!("Allow access to {target}?"),
                format!("{app} wants your authentik account to approve {target}."),
            );
        }
    };
    (title.to_owned(), message)
}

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
    let app_name = app
        .map(|a| a.name.clone())
        .or_else(|| caller.chain.first().map(|p| p.name.clone()))
        .unwrap_or_else(|| "An app".to_owned());
    let (title, message) = wording(req.operation, &app_name, &req.target);
    let account = req.account.unwrap_or_default();
    let ar = AccessRequest {
        title,
        message,
        reason: req.msg.for_current(),
        requesting_app: app_name,
        app_bundle: app.map(|a| a.path.clone()),
        authentik_host: url::Url::parse(&account.authentik_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or(account.authentik_url),
        username: account.username,
        profile_name: account.profile,
        command: caller
            .user_command()
            .map(|p| p.cmdline.clone())
            .unwrap_or_default(),
        caller_json: serde_json::to_string(&caller).unwrap_or_default(),
        details_json: serde_json::to_string(&req.details).unwrap_or_default(),
        note: req.note.unwrap_or_default(),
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
