//! The system dialog, or authentik's own prompt showing the requesting app.

use ak_macos_touchid::{AccessRequest, authenticate_with_touchid};
use eyre::{Result, WrapErr};

use crate::sys::AuthorizationRequest;

mod system;

pub async fn prompt(req: AuthorizationRequest) -> Result<bool> {
    if !req.custom_prompt {
        return system::prompt(req.msg.for_current()).await;
    }
    let app = req.caller.app.as_ref();
    let ar = AccessRequest {
        title: "authentik Access Request".to_owned(),
        reason: req.msg.for_current(),
        requesting_app: app
            .map(|a| a.name.clone())
            .or_else(|| req.caller.chain.first().map(|p| p.name.clone()))
            .unwrap_or_default(),
        app_bundle: app.map(|a| a.path.clone()),
        ..Default::default()
    };
    // Blocks until the prompt is answered.
    tokio::task::spawn_blocking(move || authenticate_with_touchid(ar))
        .await
        .wrap_err("authorization prompt panicked")
}
