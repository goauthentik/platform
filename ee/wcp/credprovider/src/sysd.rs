//! The `ak-sysd` calls this DLL makes. `sys_caps` is cached in HKLM so
//! `SetUsageScenario` does not need the daemon on every logon-screen paint.
//! `sys_auth_start_async`/`sys_auth_validate` live here rather than in
//! `ak_browser.exe`, whose service account cannot reach `ak-sysd`'s pipe
//! (`BROWSER_PRIVILEGE.md`).

use std::time::Duration;

use ak_platform::{
    generated::{
        ping::{capabilities_response::Capability, ping_client::PingClient},
        sys_auth::{
            InteractiveAuthAsyncRequest, NewAccountRequest, TokenAuthRequest,
            system_auth_interactive_client::SystemAuthInteractiveClient,
            system_auth_token_client::SystemAuthTokenClient,
        },
    },
    grpc::{grpc_request, grpc_request_timeout},
};
use eyre::Result;
use serde::{Deserialize, Serialize};
use winreg::enums::HKEY_LOCAL_MACHINE;

/// `ak_ee_wcp_e2e::harness` seeds this same key to turn on `debug`; keep the
/// name and the `Capabilities` fields in step with it.
pub(crate) const CAPABILITIES_KEY: &str =
    "SOFTWARE\\authentik Security Inc.\\Platform\\Capabilities";

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Capabilities {
    pub(crate) interactive_auth_available: bool,
    pub(crate) debug: bool,
}

pub(crate) fn sys_caps() -> Result<Capabilities> {
    let hklm = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    let (key, _disp) = hklm.create_subkey(CAPABILITIES_KEY)?;

    if let Ok(caps) = key.decode() {
        return Ok(caps);
    }

    let response =
        grpc_request(async |ch| Ok(PingClient::new(ch).capabilities(()).await?))?.into_inner();
    let authia = i32::from(Capability::AuthInteractive);
    let caps = Capabilities {
        interactive_auth_available: response.capabilities.contains(&authia),
        debug: false,
    };
    key.encode(&caps)?;
    Ok(caps)
}

/// Next to the cached [`Capabilities`], but refreshed whenever `ak-sysd` answers: it is
/// a setting, which can change at any time.
const OTHER_USER_TILE_VALUE: &str = "other_user_tile";
/// `LogonUI` waits for this before it can draw the tiles.
const OTHER_USER_TILE_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether to show the tile that isn't tied to an account. The last known answer when
/// `ak-sysd` can't be asked, as it may still be starting when the logon screen shows.
/// Whether it may create accounts is up to `ak-sysd`, see [`sys_new_account`].
pub(crate) fn shows_other_user_tile() -> bool {
    let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(CAPABILITIES_KEY)
        .map(|(key, _disp)| key);
    let live = grpc_request_timeout(OTHER_USER_TILE_TIMEOUT, async |ch| {
        Ok(PingClient::new(ch).capabilities(()).await?)
    });
    match live {
        Ok(response) => {
            let enabled = response
                .into_inner()
                .capabilities
                .contains(&i32::from(Capability::AuthOtherUserTile));
            if let Err(e) =
                key.and_then(|k| k.set_value(OTHER_USER_TILE_VALUE, &u32::from(enabled)))
            {
                log::debug!("could not cache whether to show the other user tile: {e}");
            }
            enabled
        }
        Err(e) => {
            log::debug!("could not ask whether to show the other user tile: {e}");
            key.and_then(|k| k.get_value::<u32, _>(OTHER_USER_TILE_VALUE))
                .is_ok_and(|v| v != 0)
        }
    }
}

/// Display name for the new account of `username`, who just authenticated. Fails if
/// `ak-sysd` doesn't allow creating accounts.
pub(crate) fn sys_new_account(username: &str) -> Result<String> {
    Ok(grpc_request(async |ch| {
        Ok(SystemAuthTokenClient::new(ch)
            .new_account(NewAccountRequest {
                username: username.to_owned(),
            })
            .await?)
    })?
    .into_inner()
    .name)
}

pub(crate) struct AuthStartAsync {
    pub(crate) url: String,
    pub(crate) header_token: String,
    pub(crate) header_token_v2: String,
}

/// Starts an interactive sign-in: `url` is what `ak_browser.exe` opens, and
/// `header_token` what it injects on every request that page makes, so the
/// backend can tie them back to this session.
///
/// `login_hint` is the selected tile's username, prefilled into the sign-in
/// page. Only a hint: who actually authenticated comes back from
/// [`sys_auth_validate`].
pub(crate) fn sys_auth_start_async(login_hint: Option<&str>) -> Result<AuthStartAsync> {
    let response = grpc_request(async |ch| {
        Ok(SystemAuthInteractiveClient::new(ch)
            .interactive_auth_async(InteractiveAuthAsyncRequest {
                username: login_hint.map(str::to_owned),
            })
            .await?)
    })?
    .into_inner();
    Ok(AuthStartAsync {
        url: response.url,
        header_token: response.header_token,
        header_token_v2: response.header_token_v2,
    })
}

/// Validates the token embedded in the sign-in redirect's URL. `None` covers
/// both an unextractable token and one `ak-sysd` rejects.
pub(crate) fn sys_auth_validate(url: &str) -> Result<Option<String>> {
    let Some(raw_token) = ak_ee_wcp_wire::extract_token(url) else {
        return Ok(None);
    };

    let response = grpc_request(async |ch| {
        Ok(SystemAuthTokenClient::new(ch)
            .token_auth(TokenAuthRequest {
                username: String::new(),
                token: raw_token.clone(),
            })
            .await?)
    })?
    .into_inner();

    if !response.successful {
        return Ok(None);
    }
    Ok(Some(
        response.token.map_or_default(|t| t.preferred_username),
    ))
}
