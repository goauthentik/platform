use ak_platform::{
    generated::ic_pam_fido::{FidoRequest, FidoResponse},
    grpc::decode_pb,
};
use ctap_hid_fido2::{
    Cfg, FidoKeyHidFactory,
    fidokey::{get_assertion::get_assertion_params::GetAssertionArgs, get_info::InfoOption},
};
use eyre::{OptionExt as _, Result, bail};
use pam::{constants::PAM_PROMPT_ECHO_OFF, conv::Conv};

use crate::pam_print_user;

pub(crate) fn fido2(raw: String, conv: &Conv<'_>) -> Result<FidoResponse> {
    let req = decode_pb::<FidoRequest>(raw)?;

    let mut cfg = Cfg::init();
    cfg.keep_alive_msg = String::new();
    let mut device = FidoKeyHidFactory::create(&cfg).map_err(|e| eyre::eyre!("{e:#}"))?;

    let mut assertion_args = GetAssertionArgs {
        rpid: req.rp_id,
        challenge: req.challenge,
        pin: None,
        credential_ids: req.credential_ids,
        extensions: None,
        // User verification
        uv: None,
        // User presence
        up: true,
    };

    // "preferred" only asks for the PIN when the key has one; keys without a PIN can't
    // verify the user and are accepted without it.
    let has_pin = || {
        device
            .enable_info_option(&InfoOption::ClientPin)
            .is_ok_and(|o| o == Some(true))
    };
    let pin_cstring: Option<String> = if req.uv || (req.uv_preferred && has_pin()) {
        match conv.send(PAM_PROMPT_ECHO_OFF, "Input Security key PIN: ") {
            Ok(c) => {
                if let Some(c) = c {
                    match c.as_str() {
                        Ok(d) => Some(d.to_owned()),
                        Err(e) => {
                            tracing::warn!("failed to convert pin to string: {e:?}");
                            return Err(e.into());
                        }
                    }
                } else {
                    tracing::warn!("Failed to get PIN");
                    bail!("failed to get pin");
                }
            }
            Err(_) => bail!("failed to get pin"),
        }
    } else {
        None
    };

    if let Some(pc) = &pin_cstring {
        assertion_args.pin = Some(pc);
        assertion_args.uv = None;
        // ctap-hid-fido2 always speaks PIN protocol 1, which keys may not support.
        if let Ok(info) = device.get_info()
            && !info.pin_uv_auth_protocols.contains(&1)
            && info.pin_uv_auth_protocols.contains(&2)
        {
            device.pin_protocol_version = 2;
        }
    }

    pam_print_user(conv, "Touch your security key...");
    let _ = device.wink();

    let assertions = device
        .get_assertion_with_args(&assertion_args)
        .map_err(|e| eyre::eyre!("{e:#}"))?;
    tracing::debug!("FIDO2: Authenticate Success");

    pam_print_user(conv, "Validating...");

    // Indexing would panic inside the host process (sshd, login, sudo).
    let assertion = assertions
        .first()
        .ok_or_eyre("security key returned no assertion")?;
    Ok(FidoResponse {
        credential_id: assertion.credential_id.clone(),
        signature: assertion.signature.clone(),
        authenticator_data: assertion.auth_data.clone(),
    })
}
