use ak_platform::string::PlatformString;
use ak_platform_authz_caller::Caller;
use eyre::Result;

use crate::{Operation, PromptAccount};

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod custom;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "windows")]
pub mod windows;

/// Everything a platform prompt can show.
pub struct AuthorizationRequest {
    pub operation: Operation,
    pub msg: PlatformString,
    /// Who is asking.
    pub caller: Caller,
    /// What is being authorized, e.g. a service or an audience.
    pub target: String,
    pub account: Option<PromptAccount>,
    /// authentik's own prompt instead of the system dialog (macOS and Linux only).
    pub custom_prompt: bool,
    /// What the requester said about the request, see
    /// [`AuthorizeActionBuilder::with_detail`](crate::AuthorizeActionBuilder::with_detail).
    pub details: Vec<crate::AuthDetail>,
    /// See [`AuthorizeActionBuilder::with_note`](crate::AuthorizeActionBuilder::with_note).
    pub note: Option<String>,
}

pub async fn prompt(req: AuthorizationRequest) -> Result<bool> {
    #[cfg(target_os = "macos")]
    return macos::prompt(req).await;
    #[cfg(target_os = "linux")]
    return linux::prompt(req).await;
    #[cfg(target_os = "windows")]
    return windows::prompt(req).await;
}
