//! Elevation through Authorization Services.
#![expect(unsafe_code, reason = "Authorization Services FFI")]

use std::{ffi::CString, ptr};

use security_framework_sys::authorization::{
    AuthorizationCopyRights, AuthorizationCreateFromExternalForm, AuthorizationExternalForm,
    AuthorizationFree, AuthorizationItem, AuthorizationItemSet, AuthorizationRef,
    errAuthorizationCanceled, errAuthorizationSuccess, kAuthorizationExternalFormLength,
    kAuthorizationFlagDefaults, kAuthorizationFlagExtendRights,
    kAuthorizationFlagInteractionAllowed,
};
use tonic::Status;

use crate::{client::elevate::RIGHT, generated::sys_ctrl::ElevateRequest};

/// Shown in the dialog when the client gives no prompt, under "authentik Agent wants to make
/// changes."
const PROMPT: &str =
    "Enter an administrator's password to change the domains this Mac is joined to.";

/// Authorizes [`RIGHT`] on the client's authorization, which has the Security Server
/// show the dialog in the client's session, as in Apple's
/// `EvenBetterAuthorizationSample`. The right only allows administrators, so this
/// can't succeed without one authenticating.
pub(super) async fn authenticate(first: ElevateRequest) -> Result<Vec<u8>, Status> {
    let prompt = if first.prompt.is_empty() {
        PROMPT.to_owned()
    } else {
        first.prompt
    };
    let bytes: [u8; kAuthorizationExternalFormLength] = first
        .token
        .try_into()
        .map_err(|_| Status::invalid_argument("expected an AuthorizationExternalForm"))?;
    let form = AuthorizationExternalForm {
        bytes: bytes.map(|b| libc::c_char::from_ne_bytes(b.to_ne_bytes())),
    };
    let status = tokio::task::spawn_blocking(move || copy_right(&form, &prompt))
        .await
        .map_err(|e| Status::internal(e.to_string()))??;
    if status == errAuthorizationSuccess {
        Ok(Vec::new())
    } else if status == errAuthorizationCanceled {
        Err(Status::permission_denied("the dialog was cancelled"))
    } else {
        Err(Status::permission_denied(format!(
            "authorization failed: {status}"
        )))
    }
}

/// Blocks while the dialog is up.
fn copy_right(form: &AuthorizationExternalForm, prompt: &str) -> Result<i32, Status> {
    let name = CString::new(RIGHT).map_err(|e| Status::internal(e.to_string()))?;
    let env_name = c"prompt";
    let prompt = CString::new(prompt).map_err(|e| Status::invalid_argument(e.to_string()))?;
    let mut right = AuthorizationItem {
        name: name.as_ptr(),
        valueLength: 0,
        value: ptr::null_mut(),
        flags: 0,
    };
    let mut env_item = AuthorizationItem {
        name: env_name.as_ptr(),
        valueLength: prompt.as_bytes().len(),
        value: prompt.as_ptr().cast_mut().cast(),
        flags: 0,
    };
    let rights = AuthorizationItemSet {
        count: 1,
        items: &raw mut right,
    };
    let env = AuthorizationItemSet {
        count: 1,
        items: &raw mut env_item,
    };
    let mut auth: AuthorizationRef = ptr::null_mut();
    // SAFETY: `form` is a live external form; `auth` a live out-parameter.
    let status = unsafe { AuthorizationCreateFromExternalForm(form, &raw mut auth) };
    if status != errAuthorizationSuccess {
        return Err(Status::invalid_argument(format!(
            "not a valid authorization: {status}"
        )));
    }
    // SAFETY: `auth` was just created; the item sets point at locals that outlive the
    // call; no authorized rights are copied out.
    let status = unsafe {
        AuthorizationCopyRights(
            auth,
            &raw const rights,
            &raw const env,
            kAuthorizationFlagDefaults
                | kAuthorizationFlagInteractionAllowed
                | kAuthorizationFlagExtendRights,
            ptr::null_mut(),
        )
    };
    // SAFETY: `auth` is ours and not used after this. The client's authorization keeps
    // its own reference.
    unsafe {
        AuthorizationFree(auth, kAuthorizationFlagDefaults);
    }
    Ok(status)
}
