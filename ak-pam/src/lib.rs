mod auth;
mod dir;
mod logger;
mod pam_env;
mod session;

use std::{ffi::CStr, fmt::Display};

use ak_platform::{
    log::{LogBuilder, unix::log_hook},
    string::PlatformString,
};
use ctor::ctor;
use dtor::dtor;
use eyre::{Context as _, Report};
use pam::{
    constants::{PAM_TEXT_INFO, PamFlag, PamResultCode},
    conv::Conv,
    items::{Service, User},
    module::{PamHandle, PamHooks},
};

use crate::{
    auth::{authenticate_impl, authorize::authenticate_authorize_impl},
    logger::prelude,
    session::{close_session_impl, open_session_impl},
};

pub const ENV_SESSION_ID: &str = "AUTHENTIK_SESSION_ID";

struct PAMAuthentik;
pam::pam_hooks!(PAMAuthentik);

#[ctor(unsafe)]
fn ctor() {
    LogBuilder::new(PlatformString::new_with_default("libpam-authentik"))
        .allow_platform(true)
        .allow_stdout(false)
        .enable();
    log_hook("ctor");
}

#[dtor(unsafe)]
fn dtor() {
    log_hook("dtor");
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl PamHooks for PAMAuthentik {
    fn sm_authenticate(pamh: &mut PamHandle, args: Vec<&CStr>, flags: PamFlag) -> PamResultCode {
        prelude("sm_authenticate", pamh, &args, flags);
        let svc = match get_service(pamh) {
            Ok(svc) => svc,
            Err(c) => return c.code,
        };
        match svc.as_str() {
            "sudo" => authenticate_authorize_impl(pamh, "sudo".to_owned()),
            "sudo-i" => authenticate_authorize_impl(pamh, "sudo-i".to_owned()),
            _ => authenticate_impl(pamh),
        }
        .to_pam_code("sm_authenticate".to_owned())
    }

    fn sm_open_session(pamh: &mut PamHandle, args: Vec<&CStr>, flags: PamFlag) -> PamResultCode {
        prelude("sm_open_session", pamh, &args, flags);
        open_session_impl(pamh).to_pam_code("sm_open_session".to_owned())
    }

    fn sm_close_session(pamh: &mut PamHandle, args: Vec<&CStr>, flags: PamFlag) -> PamResultCode {
        prelude("sm_close_session", pamh, &args, flags);
        close_session_impl(pamh).to_pam_code("sm_close_session".to_owned())
    }

    fn sm_setcred(pamh: &mut PamHandle, args: Vec<&CStr>, flags: PamFlag) -> PamResultCode {
        prelude("sm_setcred", pamh, &args, flags);
        let svc = match get_service(pamh) {
            Ok(svc) => svc,
            Err(c) => return c.code,
        };
        match svc.as_str() {
            "sshd" => PamResultCode::PAM_SUCCESS,
            _ => PamResultCode::PAM_IGNORE,
        }
    }

    fn acct_mgmt(pamh: &mut PamHandle, args: Vec<&CStr>, flags: PamFlag) -> PamResultCode {
        prelude("acct_mgmt", pamh, &args, flags);
        let svc = match get_service(pamh) {
            Ok(svc) => svc,
            Err(c) => return c.code,
        };
        match svc.as_str() {
            "sshd" => PamResultCode::PAM_SUCCESS,
            _ => PamResultCode::PAM_IGNORE,
        }
    }
}

pub fn get_service(pamh: &mut PamHandle) -> Result<String, PamError> {
    match pamh.get_item::<Service>() {
        Ok(Some(u)) => match String::from_utf8(u.to_bytes().to_vec()) {
            Ok(uu) => {
                let svc = uu;
                Ok(svc)
            }
            Err(e) => {
                tracing::warn!("failed to decode service: {e}");
                Err(PamResultCode::PAM_AUTH_ERR.into())
            }
        },
        Ok(None) => {
            tracing::warn!("No service");
            Err(PamResultCode::PAM_AUTH_ERR.into())
        }
        Err(e) => {
            tracing::warn!("failed to get service");
            Err(e.into())
        }
    }
}

pub fn pam_print_user(conv: &Conv<'_>, text: &str) {
    match conv.send(PAM_TEXT_INFO, text) {
        Ok(_) => {}
        Err(e) => {
            tracing::warn!("Failed to print text to user: {:?}", e);
        }
    }
}

#[derive(Debug)]
pub struct PamError {
    code: PamResultCode,
}

impl Display for PamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PAM Error code {:?}", self.code)
    }
}

impl From<PamResultCode> for PamError {
    fn from(value: PamResultCode) -> Self {
        Self { code: value }
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl std::error::Error for PamError {}

pub fn username(pamh: &mut PamHandle) -> Result<String, PamError> {
    match pamh.get_item::<User>() {
        Ok(Some(u)) => Ok(String::from_utf8(u.to_bytes().to_vec())
            .context("failed to decode user")
            .map_err(|e| {
                tracing::warn!("failed to convert username to utf8: {e:?}");
                PamError::from(PamResultCode::PAM_SESSION_ERR)
            })?),
        Ok(None) => {
            tracing::warn!("No user");
            Err(PamResultCode::PAM_SERVICE_ERR.into())
        }
        Err(e) => {
            tracing::warn!("failed to get user");
            Err(e.into())
        }
    }
}

/// Result codes that indicate a genuine failure and are worth logging.
static PAM_ERROR_CODES: [PamResultCode; 11] = [
    PamResultCode::PAM_OPEN_ERR,
    PamResultCode::PAM_SYMBOL_ERR,
    PamResultCode::PAM_SERVICE_ERR,
    PamResultCode::PAM_SYSTEM_ERR,
    PamResultCode::PAM_BUF_ERR,
    PamResultCode::PAM_AUTH_ERR,
    PamResultCode::PAM_SESSION_ERR,
    PamResultCode::PAM_CRED_ERR,
    PamResultCode::PAM_CONV_ERR,
    PamResultCode::PAM_AUTHTOK_ERR,
    PamResultCode::PAM_AUTHTOK_RECOVERY_ERR,
];

trait PamResult {
    fn to_pam_code(self, func: String) -> PamResultCode;
}

impl PamResult for Result<PamResultCode, Report> {
    fn to_pam_code(self, func: String) -> PamResultCode {
        let report = match self {
            Ok(code) => return code,
            Err(report) => report,
        };
        // Borrow the code first so the full report is still available for logging.
        let should_log = match report.downcast_ref::<PamError>() {
            Some(p) => PAM_ERROR_CODES.contains(&p.code),
            None => true,
        };
        if should_log {
            tracing::warn!("PAM Error in {func}: {report:?}");
        }
        match report.downcast::<PamError>() {
            Ok(p) => p.code,
            Err(_) => PamResultCode::PAM_SYSTEM_ERR,
        }
    }
}
