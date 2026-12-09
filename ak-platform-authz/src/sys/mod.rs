use ak_platform::string::PlatformString;
use ak_platform_authz_caller::Caller;
use eyre::Result;

use crate::Operation;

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
    pub profile: Option<String>,
    /// authentik's own prompt instead of the system dialog (macOS only).
    pub custom_prompt: bool,
}

pub async fn prompt(req: AuthorizationRequest) -> Result<bool> {
    #[cfg(target_os = "macos")]
    return macos::prompt(req).await;
    #[cfg(target_os = "linux")]
    return linux::prompt(req).await;
    #[cfg(target_os = "windows")]
    return windows::prompt(req).await;
}
