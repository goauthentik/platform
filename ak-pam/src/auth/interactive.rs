use ak_platform::{
    generated::sys_auth::{
        InteractiveAuthContinueRequest, InteractiveAuthInitRequest, InteractiveAuthRequest,
        InteractiveAuthResult, InteractiveChallenge, interactive_auth_request::InteractiveAuth,
        interactive_challenge::PromptMeta,
        system_auth_interactive_client::SystemAuthInteractiveClient,
    },
    grpc::{SysdBridge, encode_pb},
};
use pam::{
    constants::{
        PAM_ERROR_MSG, PAM_PROMPT_ECHO_OFF, PAM_PROMPT_ECHO_ON, PAM_RADIO_TYPE, PAM_TEXT_INFO,
        PamMessageStyle, PamResultCode,
    },
    conv::Conv,
};

use crate::auth::fido::fido2;

const MAX_ITER: i8 = 30;
/// Failed attempts (flow errors shown to the user) before giving up.
const MAX_AUTH_ATTEMPTS: u8 = 3;

pub(crate) fn result_to_pam_result(result: i32) -> PamResultCode {
    match InteractiveAuthResult::try_from(result) {
        Ok(InteractiveAuthResult::PamSuccess) => PamResultCode::PAM_SUCCESS,
        Ok(InteractiveAuthResult::PamPermDenied) => PamResultCode::PAM_PERM_DENIED,
        Ok(InteractiveAuthResult::PamAuthErr) => PamResultCode::PAM_AUTH_ERR,
        Err(_) => PamResultCode::PAM_SYSTEM_ERR,
    }
}

pub(crate) fn prompt_meta_to_pam_message_style(
    challenge: &InteractiveChallenge,
) -> PamMessageStyle {
    match PromptMeta::try_from(challenge.prompt_meta) {
        Ok(PromptMeta::PamErrorMsg) => PAM_ERROR_MSG,
        Ok(PromptMeta::PamPromptEchoOn) => PAM_PROMPT_ECHO_ON,
        Ok(PromptMeta::PamRadioType) => PAM_RADIO_TYPE,
        Ok(PromptMeta::PamTextInfo) => PAM_TEXT_INFO,
        _ => PAM_PROMPT_ECHO_OFF,
    }
}

/// Returns the final challenge and, if one was entered, the password, so it can
/// be handed to modules stacked after us as `PAM_AUTHTOK`.
pub(crate) fn auth_interactive<B: SysdBridge>(
    username: &str,
    conv: &Conv<'_>,
    bridge: &B,
) -> Result<(InteractiveChallenge, Option<String>), PamResultCode> {
    // Init transaction
    let mut challenge = match bridge.grpc_request(async |ch| {
        return Ok(SystemAuthInteractiveClient::new(ch)
            .interactive_auth(InteractiveAuthRequest {
                interactive_auth: Some(InteractiveAuth::Init(InteractiveAuthInitRequest {
                    username: username.to_owned(),
                })),
            })
            .await?);
    }) {
        Ok(t) => t.into_inner(),
        Err(e) => {
            tracing::warn!("failed to init interactive auth: {e}");
            return Err(PamResultCode::PAM_AUTH_ERR);
        }
    };
    let mut prev_challenge = InteractiveChallenge {
        txid: challenge.txid.clone(),
        finished: false,
        result: 0,
        prompt: String::new(),
        prompt_meta: PAM_PROMPT_ECHO_OFF,
        debug_info: String::new(),
        session_id: String::new(),
        component: String::new(),
    };
    let mut iter = -1;
    let mut failed_attempts = 0;
    let mut password = None;
    while iter <= MAX_ITER {
        iter += 1;
        tracing::debug!("{} processing challenge: {:?}", iter, challenge);
        if challenge.finished {
            let result = result_to_pam_result(challenge.result);
            if !challenge.prompt.is_empty() {
                match conv.send(
                    prompt_meta_to_pam_message_style(&challenge),
                    &challenge.prompt,
                ) {
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!("failed to send prompt");
                        return Err(e);
                    }
                }
            } else if result == PamResultCode::PAM_SUCCESS {
                return Ok((challenge, password));
            } else if result == PamResultCode::PAM_PERM_DENIED {
                let _ = conv.send(PAM_ERROR_MSG, "Access denied");
            }
            return Err(result);
        }
        let mut req_inner = InteractiveAuthContinueRequest {
            txid: challenge.txid.clone(),
            value: String::new(),
        };
        // Depending on the prompt, either prompt for data or use what we already know
        match PromptMeta::try_from(challenge.prompt_meta) {
            Ok(PromptMeta::Unspecified) => {
                tracing::warn!("Unspecified prompt meta");
                return Err(PamResultCode::PAM_ABORT);
            }
            Ok(PromptMeta::PamBinaryPrompt) => match fido2(challenge.prompt.clone(), conv) {
                Ok(r) => {
                    req_inner.value = match encode_pb(r) {
                        Ok(v) => v,
                        Err(e) => {
                            tracing::warn!("Failed to reply to WebAuthn: {}", e);
                            return Err(PamResultCode::PAM_ABORT);
                        }
                    };
                }
                Err(e) => {
                    tracing::warn!("Failed to Fido2 authenticate: {}", e);
                    let _ = conv.send(PAM_ERROR_MSG, &format!("Security key error: {e}"));
                    failed_attempts += 1;
                    if failed_attempts >= MAX_AUTH_ATTEMPTS {
                        tracing::info!("too many failed security key attempts");
                        return Err(PamResultCode::PAM_MAXTRIES);
                    }
                    continue;
                }
            },
            Ok(_) => {
                tracing::debug!("Prompt meta generic, prompt user");
                let style = prompt_meta_to_pam_message_style(&challenge);
                let credential = match conv.send(style, &challenge.prompt) {
                    Ok(c) => {
                        if let Some(c) = c {
                            if let Ok(cc) = c.as_str() {
                                cc.to_owned()
                            } else {
                                tracing::warn!(
                                    "failed to convert PAM Conversation response to string"
                                );
                                return Err(PamResultCode::PAM_ABORT);
                            }
                        } else {
                            if style == PAM_ERROR_MSG {
                                failed_attempts += 1;
                                if failed_attempts >= MAX_AUTH_ATTEMPTS {
                                    tracing::info!("too many failed authentication attempts");
                                    return Err(PamResultCode::PAM_MAXTRIES);
                                }
                            }
                            if [PAM_ERROR_MSG, PAM_TEXT_INFO].contains(&style) {
                                challenge = prev_challenge.clone();
                                tracing::debug!("Restarting loop due to message");
                                continue;
                            }
                            tracing::warn!("No PAM conversation response");
                            return Err(PamResultCode::PAM_ABORT);
                        }
                    }
                    Err(e) => {
                        return Err(e);
                    }
                };
                if challenge.component == "ak-stage-password" {
                    password = Some(credential.clone());
                }
                req_inner.value = credential;
            }
            Err(_) => {
                tracing::warn!(
                    "Failed to convert prompt meta value to allowed values: {}",
                    challenge.prompt_meta
                );
                return Err(PamResultCode::PAM_ABORT);
            }
        }
        prev_challenge = challenge;
        // Send the response
        challenge = match bridge.grpc_request(async |ch| {
            return Ok(SystemAuthInteractiveClient::new(ch)
                .interactive_auth(InteractiveAuthRequest {
                    interactive_auth: Some(InteractiveAuth::Continue(req_inner.clone())),
                })
                .await?);
        }) {
            Ok(t) => t.into_inner(),
            Err(e) => {
                tracing::warn!("failed to continue auth: {e}");
                return Err(PamResultCode::PAM_AUTH_ERR);
            }
        };
    }
    tracing::warn!("Exceeded maximum iterations");
    Err(PamResultCode::PAM_ABORT)
}
