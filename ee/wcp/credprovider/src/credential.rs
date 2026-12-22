#![expect(
    unsafe_code,
    clippy::missing_trait_methods,
    clippy::ref_as_ptr,
    trivial_casts,
    clippy::as_pointer_underscore,
    clippy::inline_always,
    reason = "COM calls and out-parameters, plus lints fired inside `windows::core::implement`'s \
              expansion"
)]

use std::sync::Mutex;

use ak_ee_wcp_wire::{FieldKind, TILE_FIELDS};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, FALSE, NTSTATUS},
        Graphics::Gdi::HBITMAP,
        Security::Credentials::{
            STATUS_ACCOUNT_DISABLED, STATUS_ACCOUNT_RESTRICTION, STATUS_LOGON_FAILURE,
        },
        UI::Shell::{
            CPGSR_NO_CREDENTIAL_FINISHED, CPGSR_NO_CREDENTIAL_NOT_FINISHED,
            CPGSR_RETURN_CREDENTIAL_FINISHED, CPSI_ERROR, CPSI_NONE, CPSI_SUCCESS, CPSI_WARNING,
            CREDENTIAL_PROVIDER_CREDENTIAL_FIELD_OPTIONS,
            CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
            CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE, CREDENTIAL_PROVIDER_FIELD_STATE,
            CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE, CREDENTIAL_PROVIDER_STATUS_ICON,
            CREDENTIAL_PROVIDER_USAGE_SCENARIO, IConnectableCredentialProviderCredential,
            IConnectableCredentialProviderCredential_Impl, ICredentialProviderCredential,
            ICredentialProviderCredential_Impl, ICredentialProviderCredential2,
            ICredentialProviderCredential2_Impl, ICredentialProviderCredentialEvents,
            ICredentialProviderCredentialWithFieldOptions,
            ICredentialProviderCredentialWithFieldOptions_Impl, IQueryContinueWithStatus,
        },
    },
    core::{BOOL, PCWSTR, PWSTR, Ref, Result, implement, w},
};

use crate::{
    accounts::{LocalAccounts, SysdDirectory, UserDirectory, is_valid_account_name},
    helpers,
    ipc::{AuthFlow, AuthResult, BrowserAuthFlow},
    strings::cotask_pwstr,
    syscalls::{
        AuthPackageLookup, KeyringPasswordStore, LocalAccountPassword, PasswordCheck,
        PasswordStore, RealSyscalls, SERVICE_ACCOUNT_NAME,
    },
    tile,
};

/// Outcome of `Connect`'s browser flow, consumed by `GetSerialization`:
/// `Connect` always succeeds and defers the decision to it.
enum Outcome {
    Completed(Logon),
    Cancelled,
    Failed {
        reason: String,
    },
    /// Authenticated, but there is no account they could use. Shown as is.
    Refused {
        message: &'static str,
    },
}

/// The account being logged on to: the tile's own, or for a tile that creates accounts,
/// that of whoever signed in.
struct Logon {
    sid: String,
    username: String,
    password: String,
}

/// The seams a `Credential` reaches the outside world through, so the sign-in
/// logic can be driven without LSA or the account database.
pub(crate) struct CredentialDeps {
    pub(crate) auth_flow: Box<dyn AuthFlow>,
    pub(crate) password: Box<dyn LocalAccountPassword>,
    pub(crate) auth_package: Box<dyn AuthPackageLookup>,
    pub(crate) store: Box<dyn PasswordStore>,
    pub(crate) accounts: Box<dyn LocalAccounts>,
    pub(crate) directory: Box<dyn UserDirectory>,
}

impl CredentialDeps {
    pub(crate) fn new(cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO) -> Self {
        let browser_exe = crate::dll_dir().join("ak_browser.exe");
        Self {
            auth_flow: Box::new(BrowserAuthFlow::new(browser_exe, cpus)),
            password: Box::new(RealSyscalls),
            auth_package: Box::new(RealSyscalls),
            store: Box::new(KeyringPasswordStore::new()),
            accounts: Box::new(RealSyscalls),
            directory: Box::new(SysdDirectory),
        }
    }
}

#[implement(
    ICredentialProviderCredential,
    ICredentialProviderCredential2,
    IConnectableCredentialProviderCredential,
    ICredentialProviderCredentialWithFieldOptions
)]
pub(crate) struct Credential {
    sid: String,
    qualified_username: String,
    is_local_user: bool,
    /// Belongs to no particular user: whoever signs in gets their account created, if
    /// `ak-sysd` allows that.
    creates_account: bool,
    cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
    deps: CredentialDeps,
    outcome: Mutex<Option<Outcome>>,
    /// The credential actually handed to LSA, kept past `GetSerialization` so
    /// `ReportResult` can rotate it once the logon has succeeded.
    serialized: Mutex<Option<Logon>>,
}

impl Credential {
    pub(crate) fn new(
        sid: String,
        qualified_username: String,
        is_local_user: bool,
        cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
        deps: CredentialDeps,
    ) -> Self {
        Self {
            sid,
            qualified_username,
            is_local_user,
            creates_account: false,
            cpus,
            deps,
            outcome: Mutex::new(None),
            serialized: Mutex::new(None),
        }
    }

    /// The tile for people without an account on this device. `sid` is the service
    /// account's, to show it there, or empty for "Other user".
    pub(crate) fn for_new_accounts(
        sid: String,
        cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
        deps: CredentialDeps,
    ) -> Self {
        Self {
            creates_account: true,
            ..Self::new(sid, String::new(), true, cpus, deps)
        }
    }
}

impl Credential_Impl {
    /// The password to hand LSA for this account: established once and reused
    /// for a local account, throwaway for a domain one. `LOCAL_PASSWORD.md`
    /// covers why it is not regenerated every time.
    fn account_password(&self, sid: &str, username: &str) -> Result<String> {
        if !self.is_local_user {
            return helpers::generate_random_password();
        }

        match self.stored_password(sid, username) {
            // Correct but no longer accepted for logon; knowing it means a
            // change still works, so the master key survives.
            Some((stored, PasswordCheck::Expired)) => {
                log::info!("Connect: stored password has expired; changing it");
                if let Some(new) = self.replace_password(sid, username, &stored) {
                    return Ok(new);
                }
            }
            Some((stored, _)) => return Ok(stored),
            None => {}
        }

        let password = helpers::generate_random_password()?;
        self.deps.password.reset(username, &password)?;
        // Costs another reset next time, but not worth failing a sign-in.
        if let Err(e) = self.deps.store.save(sid, &password) {
            log::error!("Connect: could not store the account password: {e}");
        }
        Ok(password)
    }

    /// The local account of `username`, who just authenticated, created if missing.
    ///
    /// An existing account is only used if a sign-in here set it up before (its password
    /// is in the vault), e.g. when the logon right after creating it failed. Any other
    /// has to be picked by its own tile: this one also reaches accounts the logon screen
    /// doesn't offer, like the built-in Administrator.
    fn new_account(&self, username: &str) -> std::result::Result<Logon, &'static str> {
        const FAILED: &str = "Your account could not be created on this device.";

        if !is_valid_account_name(username) || username.eq_ignore_ascii_case(SERVICE_ACCOUNT_NAME) {
            log::error!("Connect: '{username}' can't be the name of a Windows account");
            return Err("Your username can't be used as a Windows account name.");
        }
        let existing = self.deps.accounts.sid(username).map_err(|e| {
            log::error!("Connect: could not look up the account '{username}': {e}");
            FAILED
        })?;
        if let Some(sid) = existing {
            if !matches!(self.deps.store.load(&sid), Ok(Some(_))) {
                log::warn!("Connect: '{username}' already has an account, not using it");
                return Err(
                    "Your username already has an account on this device. Select it to sign in.",
                );
            }
            let password = self.account_password(&sid, username).map_err(|e| {
                log::error!("Connect: could not establish a password: {e}");
                FAILED
            })?;
            return Ok(Logon {
                sid,
                username: username.to_owned(),
                password,
            });
        }

        let full_name = self.deps.directory.full_name(username).map_err(|e| {
            log::error!("Connect: not creating an account for '{username}': {e}");
            FAILED
        })?;
        let created = helpers::generate_random_password().and_then(|password| {
            let sid = self.deps.accounts.create(username, &full_name, &password)?;
            Ok((sid, password))
        });
        let (sid, password) = created.map_err(|e| {
            log::error!("Connect: could not create the account '{username}': {e}");
            FAILED
        })?;
        log::info!("Connect: created the account '{username}' ({sid})");
        // For later sign-ins, which use the account's own tile. Without it, they reset it.
        if let Err(e) = self.deps.store.save(&sid, &password) {
            log::error!("Connect: could not store the account password: {e}");
        }
        Ok(Logon {
            sid,
            username: username.to_owned(),
            password,
        })
    }

    /// `None` when there is nothing usable to reuse.
    fn stored_password(&self, sid: &str, username: &str) -> Option<(String, PasswordCheck)> {
        let stored = match self.deps.store.load(sid) {
            Ok(Some(stored)) => stored,
            Ok(None) => return None,
            // A broken vault is a miss, not a failure.
            Err(e) => {
                log::error!("Connect: could not read the stored password: {e}");
                return None;
            }
        };

        match self.deps.password.validate(username, &stored) {
            Ok(PasswordCheck::Rejected) => {
                log::info!("Connect: stored password was rejected; resetting the account");
                None
            }
            Ok(check) => Some((stored, check)),
            // Inconclusive, not wrong: resetting on a guess destroys the master
            // key, where reusing costs at worst one failed logon.
            Err(e) => {
                log::warn!("Connect: could not verify the stored password ({e}); using it anyway");
                Some((stored, PasswordCheck::Valid))
            }
        }
    }

    /// Swap `old` for a freshly generated password. Best-effort: a
    /// minimum-password-age policy rejects this on every logon, and the stored
    /// password stays valid either way.
    fn replace_password(&self, sid: &str, username: &str, old: &str) -> Option<String> {
        let new = match helpers::generate_random_password() {
            Ok(new) => new,
            Err(e) => {
                log::error!("failed to generate a replacement password: {e}");
                return None;
            }
        };

        if let Err(e) = self.deps.password.change(username, old, &new) {
            log::warn!("password change failed ({e}); keeping the current one");
            return None;
        }

        // Leaves the account with a password the vault does not know, which
        // `validate` catches next sign-in at the cost of one reset.
        if let Err(e) = self.deps.store.save(sid, &new) {
            log::error!("changed the account password but could not store it: {e}");
        }
        Some(new)
    }
}

impl ICredentialProviderCredential_Impl for Credential_Impl {
    fn Advise(&self, _pcpce: Ref<'_, ICredentialProviderCredentialEvents>) -> Result<()> {
        Ok(())
    }

    fn UnAdvise(&self) -> Result<()> {
        Ok(())
    }

    /// Starts the browser host now, so `WebView2`'s several seconds of startup
    /// happen while the person is still deciding to click. No sign-in begins
    /// here — see `AuthFlow::preload`.
    fn SetSelected(&self) -> Result<BOOL> {
        self.deps.auth_flow.preload();
        Ok(FALSE)
    }

    fn SetDeselected(&self) -> Result<()> {
        self.deps.auth_flow.discard();
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.serialized.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    #[expect(
        clippy::similar_names,
        reason = "parameter names from the ICredentialProviderCredential definition"
    )]
    fn GetFieldState(
        &self,
        dwfieldid: u32,
        pcpfs: *mut CREDENTIAL_PROVIDER_FIELD_STATE,
        pcpfis: *mut CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE,
    ) -> Result<()> {
        let (state, interactive) = tile::field_state_at(dwfieldid)?;
        // SAFETY: `LogonUI` passes valid, writable out-parameters.
        unsafe {
            *pcpfs = state;
            *pcpfis = interactive;
        }
        Ok(())
    }

    fn GetStringValue(&self, dwfieldid: u32) -> Result<PWSTR> {
        let field = TILE_FIELDS
            .get(usize::try_from(dwfieldid).unwrap_or(usize::MAX))
            .ok_or_else(|| windows::core::Error::from(E_INVALIDARG))?;
        Ok(match field.kind {
            FieldKind::TileImage => PWSTR::null(),
            _ => cotask_pwstr(field.text),
        })
    }

    fn GetBitmapValue(&self, dwfieldid: u32) -> Result<HBITMAP> {
        let field = TILE_FIELDS
            .get(usize::try_from(dwfieldid).unwrap_or(usize::MAX))
            .ok_or_else(|| windows::core::Error::from(E_INVALIDARG))?;
        if field.kind != FieldKind::TileImage {
            return Err(E_NOTIMPL.into());
        }
        tile::load_tile_bitmap()
    }

    fn GetCheckboxValue(
        &self,
        _dwfieldid: u32,
        _pbchecked: *mut BOOL,
        _ppszlabel: *mut PWSTR,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSubmitButtonValue(&self, dwfieldid: u32) -> Result<u32> {
        let field = TILE_FIELDS
            .get(usize::try_from(dwfieldid).unwrap_or(usize::MAX))
            .ok_or_else(|| windows::core::Error::from(E_INVALIDARG))?;
        if field.kind == FieldKind::SubmitButton {
            Ok(dwfieldid)
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetComboBoxValueCount(
        &self,
        _dwfieldid: u32,
        _pcitems: *mut u32,
        _pdwselecteditem: *mut u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetComboBoxValueAt(&self, _dwfieldid: u32, _dwitem: u32) -> Result<PWSTR> {
        Err(E_INVALIDARG.into())
    }

    fn SetStringValue(&self, _dwfieldid: u32, _psz: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn SetCheckboxValue(&self, _dwfieldid: u32, _bchecked: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn SetComboBoxSelectedValue(&self, _dwfieldid: u32, _dwselecteditem: u32) -> Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn CommandLinkClicked(&self, _dwfieldid: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSerialization(
        &self,
        pcpgsr: *mut CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE,
        pcpcs: *mut CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
        ppszoptionalstatustext: *mut PWSTR,
        pcpsioptionalstatusicon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        let outcome = self
            .outcome
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();

        // SAFETY: `LogonUI` passes valid, writable out-parameters.
        unsafe {
            *ppszoptionalstatustext = PWSTR::null();
            *pcpsioptionalstatusicon = CPSI_NONE;
        }

        let logon = match outcome {
            Some(Outcome::Completed(logon)) => logon,
            // `Some(Cancelled)` and `None` (the latter meaning `Connect` never
            // ran, or `SetDeselected` cleared it first) reach the user as the
            // same string; only the log line tells them apart.
            cancelled_or_missing @ (Some(Outcome::Cancelled) | None) => {
                if cancelled_or_missing.is_some() {
                    log::info!("GetSerialization: sign-in was cancelled");
                } else {
                    log::warn!("GetSerialization: no outcome recorded; Connect did not run");
                }
                // SAFETY: as above.
                unsafe {
                    *pcpgsr = CPGSR_NO_CREDENTIAL_FINISHED;
                    *ppszoptionalstatustext = cotask_pwstr("Login attempt cancelled");
                    *pcpsioptionalstatusicon = CPSI_WARNING;
                }
                return Ok(());
            }
            Some(Outcome::Refused { message }) => {
                // SAFETY: as above.
                unsafe {
                    *pcpgsr = CPGSR_NO_CREDENTIAL_FINISHED;
                    *ppszoptionalstatustext = cotask_pwstr(message);
                    *pcpsioptionalstatusicon = CPSI_ERROR;
                }
                return Ok(());
            }
            Some(Outcome::Failed { reason }) => {
                log::error!("GetSerialization: sign-in failed: {reason}");
                // SAFETY: as above.
                unsafe {
                    *pcpgsr = CPGSR_NO_CREDENTIAL_FINISHED;
                    *ppszoptionalstatustext = cotask_pwstr("Sign-in failed. Please try again.");
                    *pcpsioptionalstatusicon = CPSI_ERROR;
                }
                return Ok(());
            }
        };

        let packed = if self.is_local_user {
            // Win32 reads "." as this machine, so an unset COMPUTERNAME still
            // scopes the logon to the local account database.
            let domain = std::env::var("COMPUTERNAME").unwrap_or_else(|_| ".".to_owned());
            helpers::pack_kerb_interactive_unlock_logon(
                &domain,
                &logon.username,
                &logon.password,
                self.cpus,
            )
        } else {
            helpers::pack_authentication_buffer(&logon.username, &logon.password)
        };

        let (buf, len) = match packed {
            Ok(v) => v,
            Err(e) => {
                log::error!("failed to pack credential serialization: {e}");
                // SAFETY: as above.
                unsafe {
                    *pcpgsr = CPGSR_NO_CREDENTIAL_NOT_FINISHED;
                }
                return Ok(());
            }
        };

        let auth_package = match self.deps.auth_package.negotiate_package() {
            Ok(pkg) => pkg,
            Err(e) => {
                log::error!("failed to resolve Negotiate auth package: {e}");
                // SAFETY: `buf` came from `CoTaskMemAlloc` in the packing call and
                // is not handed out; the out-parameter is valid as above.
                unsafe {
                    windows::Win32::System::Com::CoTaskMemFree(Some(
                        buf.cast_const().cast::<std::ffi::c_void>(),
                    ));
                    *pcpgsr = CPGSR_NO_CREDENTIAL_NOT_FINISHED;
                }
                return Ok(());
            }
        };

        // SAFETY: `LogonUI` passes valid, writable out-parameters, and takes
        // ownership of `buf` with the serialization.
        unsafe {
            (*pcpcs).rgbSerialization = buf;
            (*pcpcs).cbSerialization = len;
            (*pcpcs).ulAuthenticationPackage = auth_package;
            (*pcpcs).clsidCredentialProvider = crate::CLSID_CREDENTIAL_PROVIDER;
            *pcpsioptionalstatusicon = CPSI_SUCCESS;
            *pcpgsr = CPGSR_RETURN_CREDENTIAL_FINISHED;
        }
        log::info!(
            "GetSerialization: packed credential for '{}'",
            logon.username
        );
        // Only a submitted credential is eligible for rotation, hence here
        // rather than in `Connect`.
        *self.serialized.lock().unwrap_or_else(|e| e.into_inner()) = Some(logon);
        Ok(())
    }

    fn ReportResult(
        &self,
        ntsstatus: NTSTATUS,
        _ntssubstatus: NTSTATUS,
        ppszoptionalstatustext: *mut PWSTR,
        pcpsioptionalstatusicon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        let submitted = self
            .serialized
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();

        // STATUS_SUCCESS: the logon session exists, so the submitted password
        // is cached in it and can be changed rather than reset.
        if ntsstatus.0 == 0_i32
            && self.is_local_user
            && let Some(logon) = submitted
        {
            let _ = self.replace_password(&logon.sid, &logon.username, &logon.password);
        }

        let (text, icon) = match ntsstatus {
            STATUS_LOGON_FAILURE => (Some("Incorrect password or username."), CPSI_ERROR),
            STATUS_ACCOUNT_RESTRICTION | STATUS_ACCOUNT_DISABLED => {
                (Some("The account is disabled."), CPSI_WARNING)
            }
            _ => (None, CPSI_NONE),
        };

        // SAFETY: `LogonUI` passes valid, writable out-parameters.
        unsafe {
            *ppszoptionalstatustext = text.map_or(PWSTR::null(), cotask_pwstr);
            *pcpsioptionalstatusicon = icon;
        }
        Ok(())
    }
}

impl ICredentialProviderCredential2_Impl for Credential_Impl {
    fn GetUserSid(&self) -> Result<PWSTR> {
        if self.sid.is_empty() {
            Ok(PWSTR::null())
        } else {
            Ok(cotask_pwstr(&self.sid))
        }
    }
}

impl ICredentialProviderCredentialWithFieldOptions_Impl for Credential_Impl {
    fn GetFieldOptions(
        &self,
        fieldid: u32,
    ) -> Result<CREDENTIAL_PROVIDER_CREDENTIAL_FIELD_OPTIONS> {
        tile::field_options_at(fieldid)
    }
}

impl IConnectableCredentialProviderCredential_Impl for Credential_Impl {
    fn Connect(&self, pqcws: Ref<'_, IQueryContinueWithStatus>) -> Result<()> {
        log::info!(
            "Connect: starting sign-in for '{}' (local: {}, creates account: {})",
            self.qualified_username,
            self.is_local_user,
            self.creates_account
        );
        // Only a hint: `usernames_match` below is what decides whether whoever
        // authenticated is this tile's user.
        let login_hint = expected_username(&self.qualified_username, self.is_local_user);
        let login_hint = (!login_hint.is_empty()).then(|| login_hint.to_owned());
        if let Some(q) = pqcws.as_ref() {
            // SAFETY: `q` is the live callback `LogonUI` passed for this call,
            // and `w!` yields a static NUL-terminated string.
            unsafe {
                let _ = q.SetStatusMessage(w!("Please sign in to your authentik account..."));
            }
        }

        let mut should_continue = || -> bool {
            match pqcws.as_ref() {
                // SAFETY: `q` is the live callback `LogonUI` passed for this call.
                Some(q) => unsafe { q.QueryContinue() }.is_ok(),
                None => true,
            }
        };

        let result = self
            .deps
            .auth_flow
            .run(login_hint.as_deref(), &mut should_continue);

        let outcome = match result {
            AuthResult::Completed { username } if self.creates_account => {
                match self.new_account(&username) {
                    Ok(logon) => Outcome::Completed(logon),
                    Err(message) => Outcome::Refused { message },
                }
            }
            AuthResult::Completed { username } => {
                if !usernames_match(&username, &self.qualified_username, self.is_local_user) {
                    log::warn!(
                        "Connect: authenticated username '{username}' does not match tile user \
                         '{}'",
                        self.qualified_username
                    );
                    // Failing `Connect` directly rather than deferring to
                    // `GetSerialization` also suppresses the tile's Disconnect
                    // button.
                    return Err(E_FAIL.into());
                }

                let password = match self.account_password(&self.sid, &username) {
                    Ok(password) => password,
                    Err(e) => {
                        log::error!("Connect: could not establish a password: {e}");
                        return Err(E_FAIL.into());
                    }
                };

                Outcome::Completed(Logon {
                    sid: self.sid.clone(),
                    username,
                    password,
                })
            }
            AuthResult::Cancelled => Outcome::Cancelled,
            AuthResult::Failed { reason } => Outcome::Failed { reason },
        };

        *self.outcome.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
        Ok(())
    }

    fn Disconnect(&self) -> Result<()> {
        Ok(())
    }
}

/// The username the browser flow is expected to authenticate as: a local
/// account's tile is qualified `domain\username`, and only the username
/// portion is what authentik knows the person by.
///
/// Both the hint sent into the flow and the check on the way back out come
/// from here, so a tile cannot suggest one username and accept another.
fn expected_username(qualified: &str, is_local_user: bool) -> &str {
    if is_local_user {
        qualified.rsplit('\\').next().unwrap_or(qualified)
    } else {
        qualified
    }
}

fn usernames_match(authenticated: &str, qualified: &str, is_local_user: bool) -> bool {
    expected_username(qualified, is_local_user).eq_ignore_ascii_case(authenticated)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use windows::{
        Win32::{
            Security::Authentication::Identity::KERB_INTERACTIVE_UNLOCK_LOGON,
            System::Com::CoTaskMemFree,
            UI::Shell::{
                CPGSR_RETURN_CREDENTIAL_FINISHED, CPUS_LOGON,
                CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
                CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE, CREDENTIAL_PROVIDER_STATUS_ICON,
            },
        },
        core::Interface,
    };

    use super::*;
    use crate::syscalls::PasswordCheck;

    const SID: &str = "S-1-5-21-1-2-3-1001";
    const NEW_SID: &str = "S-1-5-21-1-2-3-1002";
    const AUTH_PACKAGE: u32 = 7;

    #[derive(Clone)]
    struct FakeAuthFlow {
        result: AuthResult,
        /// The hint each `run` was handed.
        hints: Arc<Mutex<Vec<Option<String>>>>,
    }

    impl FakeAuthFlow {
        fn completed(username: &str) -> Self {
            Self {
                result: AuthResult::Completed {
                    username: username.to_string(),
                },
                hints: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn hints(&self) -> Vec<Option<String>> {
            self.hints.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }
    }

    impl AuthFlow for FakeAuthFlow {
        fn run(
            &self,
            login_hint: Option<&str>,
            _should_continue: &mut dyn FnMut() -> bool,
        ) -> AuthResult {
            self.hints
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(login_hint.map(str::to_string));
            self.result.clone()
        }
    }

    /// Counts the preload/discard calls the tile's selection drives.
    #[derive(Default)]
    struct CountingAuthFlow {
        preloads: std::sync::atomic::AtomicUsize,
        discards: std::sync::atomic::AtomicUsize,
    }

    impl CountingAuthFlow {
        fn counts(&self) -> (usize, usize) {
            (
                self.preloads.load(std::sync::atomic::Ordering::SeqCst),
                self.discards.load(std::sync::atomic::Ordering::SeqCst),
            )
        }
    }

    impl AuthFlow for std::sync::Arc<CountingAuthFlow> {
        fn run(
            &self,
            _login_hint: Option<&str>,
            _should_continue: &mut dyn FnMut() -> bool,
        ) -> AuthResult {
            AuthResult::Cancelled
        }

        fn preload(&self) {
            self.preloads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn discard(&self) {
            self.discards
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    struct FakeAuthPackage;

    impl AuthPackageLookup for FakeAuthPackage {
        fn negotiate_package(&self) -> Result<u32> {
            Ok(AUTH_PACKAGE)
        }
    }

    /// Tracks the account's password and how each call was made, so a test can
    /// assert a rotation went through `change` rather than `reset`.
    #[derive(Default)]
    struct AccountState {
        password: Option<String>,
        check: Option<PasswordCheck>,
        change_fails: bool,
        resets: Vec<String>,
        changes: Vec<(String, String)>,
    }

    #[derive(Clone, Default)]
    struct FakePassword(Arc<Mutex<AccountState>>);

    impl FakePassword {
        fn state(&self) -> std::sync::MutexGuard<'_, AccountState> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    impl LocalAccountPassword for FakePassword {
        fn reset(&self, _username: &str, password: &str) -> Result<()> {
            let mut state = self.state();
            state.resets.push(password.to_string());
            state.password = Some(password.to_string());
            Ok(())
        }

        fn change(&self, _username: &str, old: &str, new: &str) -> Result<()> {
            let mut state = self.state();
            if state.change_fails {
                return Err(E_FAIL.into());
            }
            state.changes.push((old.to_string(), new.to_string()));
            state.password = Some(new.to_string());
            Ok(())
        }

        fn validate(&self, _username: &str, password: &str) -> Result<PasswordCheck> {
            let state = self.state();
            match state.check {
                // Inconclusive: the case that must not trigger a reset.
                None => Err(E_FAIL.into()),
                Some(PasswordCheck::Valid) if state.password.as_deref() == Some(password) => {
                    Ok(PasswordCheck::Valid)
                }
                Some(PasswordCheck::Valid) => Ok(PasswordCheck::Rejected),
                Some(PasswordCheck::Expired) => Ok(PasswordCheck::Expired),
                Some(PasswordCheck::Rejected) => Ok(PasswordCheck::Rejected),
            }
        }
    }

    #[derive(Clone, Default)]
    struct FakeStore {
        entries: Arc<Mutex<HashMap<String, String>>>,
        load_fails: bool,
        save_fails: bool,
    }

    impl FakeStore {
        fn get(&self, sid: &str) -> Option<String> {
            self.entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(sid)
                .cloned()
        }
    }

    impl PasswordStore for FakeStore {
        fn load(&self, sid: &str) -> eyre::Result<Option<String>> {
            if self.load_fails {
                return Err(eyre::eyre!("vault unreachable"));
            }
            Ok(self.get(sid))
        }

        fn save(&self, sid: &str, password: &str) -> eyre::Result<()> {
            if self.save_fails {
                return Err(eyre::eyre!("vault read-only"));
            }
            self.entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(sid.to_string(), password.to_string());
            Ok(())
        }
    }

    /// The machine's accounts by name, and what `create` was called with.
    #[derive(Clone, Default)]
    struct FakeAccounts {
        existing: Arc<Mutex<HashMap<String, String>>>,
        created: Arc<Mutex<Vec<(String, String, String)>>>,
    }

    impl LocalAccounts for FakeAccounts {
        fn sid(&self, username: &str) -> Result<Option<String>> {
            Ok(self.existing.lock().unwrap().get(username).cloned())
        }

        fn create(&self, username: &str, full_name: &str, password: &str) -> Result<String> {
            self.created.lock().unwrap().push((
                username.to_string(),
                full_name.to_string(),
                password.to_string(),
            ));
            self.existing
                .lock()
                .unwrap()
                .insert(username.to_string(), NEW_SID.to_string());
            Ok(NEW_SID.to_string())
        }
    }

    /// `None` stands in for `ak-sysd` refusing to create accounts.
    struct FakeDirectory(Option<&'static str>);

    impl UserDirectory for FakeDirectory {
        fn full_name(&self, _username: &str) -> eyre::Result<String> {
            self.0
                .map(str::to_string)
                .ok_or_else(|| eyre::eyre!("creating accounts is turned off"))
        }
    }

    fn new_account_credential(
        username: &str,
        directory: FakeDirectory,
        accounts: &FakeAccounts,
        password: &FakePassword,
        store: &FakeStore,
    ) -> ICredentialProviderCredential {
        Credential::for_new_accounts(
            SID.to_string(),
            CPUS_LOGON,
            CredentialDeps {
                auth_flow: Box::new(FakeAuthFlow::completed(username)),
                password: Box::new(password.clone()),
                auth_package: Box::new(FakeAuthPackage),
                store: Box::new(store.clone()),
                accounts: Box::new(accounts.clone()),
                directory: Box::new(directory),
            },
        )
        .into()
    }

    fn credential_for(
        qualified: &str,
        is_local_user: bool,
        flow: &FakeAuthFlow,
        password: &FakePassword,
        store: &FakeStore,
    ) -> ICredentialProviderCredential {
        Credential::new(
            SID.to_string(),
            qualified.to_string(),
            is_local_user,
            CPUS_LOGON,
            CredentialDeps {
                auth_flow: Box::new(flow.clone()),
                password: Box::new(password.clone()),
                auth_package: Box::new(FakeAuthPackage),
                store: Box::new(store.clone()),
                accounts: Box::new(FakeAccounts::default()),
                directory: Box::new(FakeDirectory(None)),
            },
        )
        .into()
    }

    fn credential(
        is_local_user: bool,
        password: &FakePassword,
        store: &FakeStore,
    ) -> ICredentialProviderCredential {
        let qualified = if is_local_user {
            r"COMPUTER\alice"
        } else {
            "alice"
        };
        credential_for(
            qualified,
            is_local_user,
            &FakeAuthFlow::completed("alice"),
            password,
            store,
        )
    }

    fn connect(credential: &ICredentialProviderCredential) {
        let connectable: IConnectableCredentialProviderCredential = credential.cast().unwrap();
        unsafe { connectable.Connect(None) }.unwrap();
    }

    /// A credential whose only interesting dependency is its `AuthFlow`.
    fn credential_with_auth_flow(flow: impl AuthFlow + 'static) -> Credential {
        Credential::new(
            SID.to_string(),
            "alice".to_string(),
            false,
            CPUS_LOGON,
            CredentialDeps {
                auth_flow: Box::new(flow),
                password: Box::new(FakePassword::default()),
                auth_package: Box::new(FakeAuthPackage),
                store: Box::new(FakeStore::default()),
                accounts: Box::new(FakeAccounts::default()),
                directory: Box::new(FakeDirectory(None)),
            },
        )
    }

    /// WebView2 takes seconds to build an environment, and doing it on submit
    /// is the whole delay this exists to remove.
    #[test]
    fn selecting_the_tile_preloads_the_browser() {
        let flow = std::sync::Arc::new(CountingAuthFlow::default());
        let credential: ICredentialProviderCredential =
            credential_with_auth_flow(flow.clone()).into();

        let auto_submit = unsafe { credential.SetSelected() }.unwrap();

        assert_eq!(flow.counts(), (1, 0));
        assert_eq!(
            auto_submit, FALSE,
            "preloading must not make the tile submit itself"
        );
    }

    /// Otherwise a browser is left on the logon screen waiting for a sign-in
    /// that is never coming.
    #[test]
    fn deselecting_the_tile_discards_the_preloaded_browser() {
        let flow = std::sync::Arc::new(CountingAuthFlow::default());
        let credential: ICredentialProviderCredential =
            credential_with_auth_flow(flow.clone()).into();

        let _ = unsafe { credential.SetSelected() }.unwrap();
        unsafe { credential.SetDeselected() }.unwrap();

        assert_eq!(flow.counts(), (1, 1));
    }

    /// Ordinary behavior at a logon screen, and each round has to leave
    /// exactly one browser warming.
    #[test]
    fn reselecting_the_tile_preloads_again() {
        let flow = std::sync::Arc::new(CountingAuthFlow::default());
        let credential: ICredentialProviderCredential =
            credential_with_auth_flow(flow.clone()).into();

        for _ in 0..3 {
            let _ = unsafe { credential.SetSelected() }.unwrap();
            unsafe { credential.SetDeselected() }.unwrap();
        }

        assert_eq!(flow.counts(), (3, 3));
    }

    /// Drives `Connect` then `GetSerialization`. The returned buffer is the
    /// caller's to free.
    fn submit(
        credential: &ICredentialProviderCredential,
    ) -> Option<CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION> {
        connect(credential);

        let mut response = CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE::default();
        let mut serialization = CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION::default();
        let mut status_text = PWSTR::null();
        let mut status_icon = CREDENTIAL_PROVIDER_STATUS_ICON::default();
        unsafe {
            credential
                .GetSerialization(
                    &mut response,
                    &mut serialization,
                    &mut status_text,
                    &mut status_icon,
                )
                .unwrap();
        }
        (response == CPGSR_RETURN_CREDENTIAL_FINISHED).then_some(serialization)
    }

    /// The password packed for LSA. Local accounts only: domain accounts use
    /// `CredPackAuthenticationBufferW`, which is not this layout.
    fn sign_in(credential: &ICredentialProviderCredential) -> Option<String> {
        let buf = submit(credential)?.rgbSerialization;
        let password = unsafe {
            let logon = &(*(buf as *const KERB_INTERACTIVE_UNLOCK_LOGON)).Logon;
            let ptr = buf.add(logon.Password.Buffer.0 as usize) as *const u16;
            let chars = std::slice::from_raw_parts(ptr, logon.Password.Length as usize / 2);
            String::from_utf16_lossy(chars)
        };
        unsafe { CoTaskMemFree(Some(buf as *const _)) };
        Some(password)
    }

    fn report_result(credential: &ICredentialProviderCredential, status: NTSTATUS) {
        let mut status_text = PWSTR::null();
        let mut status_icon = CREDENTIAL_PROVIDER_STATUS_ICON::default();
        unsafe {
            credential
                .ReportResult(status, NTSTATUS(0), &mut status_text, &mut status_icon)
                .unwrap();
        }
    }

    #[test]
    fn first_sign_in_resets_the_account_and_stores_the_password() {
        let password = FakePassword::default();
        let store = FakeStore::default();
        let cred = credential(true, &password, &store);

        let serialized = sign_in(&cred).unwrap();

        assert_eq!(password.state().resets, vec![serialized.clone()]);
        assert_eq!(store.get(SID).as_deref(), Some(serialized.as_str()));
    }

    #[test]
    fn a_valid_stored_password_is_reused_without_a_reset() {
        let password = FakePassword::default();
        password.state().password = Some("stored".to_string());
        password.state().check = Some(PasswordCheck::Valid);
        let store = FakeStore::default();
        store.save(SID, "stored").unwrap();

        let serialized = sign_in(&credential(true, &password, &store)).unwrap();

        assert_eq!(serialized, "stored");
        assert!(password.state().resets.is_empty());
    }

    #[test]
    fn a_rejected_stored_password_triggers_a_reset() {
        let password = FakePassword::default();
        password.state().password = Some("current".to_string());
        password.state().check = Some(PasswordCheck::Valid);
        let store = FakeStore::default();
        store.save(SID, "stale").unwrap();

        let serialized = sign_in(&credential(true, &password, &store)).unwrap();

        assert_ne!(serialized, "stale");
        assert_eq!(password.state().resets, vec![serialized.clone()]);
        assert_eq!(store.get(SID).as_deref(), Some(serialized.as_str()));
    }

    #[test]
    fn an_expired_stored_password_is_changed_rather_than_reset() {
        let password = FakePassword::default();
        password.state().password = Some("stored".to_string());
        password.state().check = Some(PasswordCheck::Expired);
        let store = FakeStore::default();
        store.save(SID, "stored").unwrap();

        let serialized = sign_in(&credential(true, &password, &store)).unwrap();

        assert!(password.state().resets.is_empty());
        assert_eq!(
            password.state().changes,
            vec![("stored".to_string(), serialized.clone())]
        );
        assert_eq!(store.get(SID).as_deref(), Some(serialized.as_str()));
    }

    #[test]
    fn an_unverifiable_stored_password_is_used_without_a_reset() {
        let password = FakePassword::default();
        let store = FakeStore::default();
        store.save(SID, "stored").unwrap();

        // `check` is None, so `validate` errors: resetting on a guess would
        // orphan the master key.
        let serialized = sign_in(&credential(true, &password, &store)).unwrap();

        assert_eq!(serialized, "stored");
        assert!(password.state().resets.is_empty());
    }

    #[test]
    fn a_broken_vault_still_signs_in() {
        let password = FakePassword::default();
        let store = FakeStore {
            load_fails: true,
            save_fails: true,
            ..FakeStore::default()
        };

        let serialized = sign_in(&credential(true, &password, &store)).unwrap();

        assert_eq!(password.state().resets, vec![serialized]);
    }

    #[test]
    fn a_domain_user_touches_neither_the_store_nor_the_account() {
        let password = FakePassword::default();
        let store = FakeStore::default();

        let serialization = submit(&credential(false, &password, &store)).unwrap();
        unsafe { CoTaskMemFree(Some(serialization.rgbSerialization as *const _)) };

        assert_eq!(serialization.ulAuthenticationPackage, AUTH_PACKAGE);
        assert!(password.state().resets.is_empty());
        assert!(password.state().changes.is_empty());
        assert_eq!(store.get(SID), None);
    }

    #[test]
    fn a_successful_logon_rotates_the_password_with_a_change() {
        let password = FakePassword::default();
        let store = FakeStore::default();
        let cred = credential(true, &password, &store);

        let serialized = sign_in(&cred).unwrap();
        report_result(&cred, NTSTATUS(0));

        let state = password.state();
        assert_eq!(state.changes.len(), 1);
        assert_eq!(state.changes[0].0, serialized);
        let rotated = state.changes[0].1.clone();
        assert_ne!(rotated, serialized);
        drop(state);
        assert_eq!(store.get(SID).as_deref(), Some(rotated.as_str()));
        assert_eq!(password.state().resets.len(), 1);
    }

    #[test]
    fn a_failed_logon_rotates_nothing() {
        let password = FakePassword::default();
        let store = FakeStore::default();
        let cred = credential(true, &password, &store);

        let serialized = sign_in(&cred).unwrap();
        report_result(&cred, STATUS_LOGON_FAILURE);

        assert!(password.state().changes.is_empty());
        assert_eq!(store.get(SID).as_deref(), Some(serialized.as_str()));
    }

    #[test]
    fn a_failed_rotation_leaves_the_stored_password_intact() {
        let password = FakePassword::default();
        password.state().change_fails = true;
        let store = FakeStore::default();
        let cred = credential(true, &password, &store);

        let serialized = sign_in(&cred).unwrap();
        report_result(&cred, NTSTATUS(0));

        assert!(password.state().changes.is_empty());
        assert_eq!(store.get(SID).as_deref(), Some(serialized.as_str()));
    }

    #[test]
    fn deselecting_the_tile_cancels_a_pending_rotation() {
        let password = FakePassword::default();
        let store = FakeStore::default();
        let cred = credential(true, &password, &store);

        sign_in(&cred).unwrap();
        unsafe { cred.SetDeselected() }.unwrap();
        report_result(&cred, NTSTATUS(0));

        assert!(password.state().changes.is_empty());
    }

    #[test]
    fn signing_in_without_an_account_creates_it() {
        let (accounts, password, store) = Default::default();
        let cred = new_account_credential(
            "alice",
            FakeDirectory(Some("Alice Smith")),
            &accounts,
            &password,
            &store,
        );

        let serialized = sign_in(&cred).unwrap();

        assert_eq!(
            *accounts.created.lock().unwrap(),
            vec![(
                "alice".to_string(),
                "Alice Smith".to_string(),
                serialized.clone()
            )]
        );
        assert_eq!(store.get(NEW_SID).as_deref(), Some(serialized.as_str()));

        // Rotated under the new account, not the one the tile is shown on.
        report_result(&cred, NTSTATUS(0));
        assert_eq!(password.state().changes.len(), 1);
        assert_ne!(store.get(NEW_SID).as_deref(), Some(serialized.as_str()));
        assert_eq!(store.get(SID), None);
    }

    /// Whether or not the password could be changed after the first logon, a reset would
    /// lose what the user encrypted since.
    #[test]
    fn later_sign_ins_reuse_the_password_of_a_created_account() {
        for change_fails in [false, true] {
            let (accounts, password, store): (_, FakePassword, FakeStore) = Default::default();
            let cred = new_account_credential(
                "alice",
                FakeDirectory(Some("Alice Smith")),
                &accounts,
                &password,
                &store,
            );
            let first = sign_in(&cred).unwrap();
            {
                let mut state = password.state();
                state.password = Some(first);
                state.check = Some(PasswordCheck::Valid);
                state.change_fails = change_fails;
            }
            report_result(&cred, NTSTATUS(0));

            let own_tile: ICredentialProviderCredential = Credential::new(
                NEW_SID.to_string(),
                r"COMPUTER\alice".to_string(),
                true,
                CPUS_LOGON,
                CredentialDeps {
                    auth_flow: Box::new(FakeAuthFlow::completed("alice")),
                    password: Box::new(password.clone()),
                    auth_package: Box::new(FakeAuthPackage),
                    store: Box::new(store.clone()),
                    accounts: Box::new(accounts.clone()),
                    directory: Box::new(FakeDirectory(None)),
                },
            )
            .into();
            let second = sign_in(&own_tile);

            assert_eq!(second, password.state().password);
            assert!(password.state().resets.is_empty());
        }
    }

    #[test]
    fn an_account_created_before_is_used_again() {
        let (accounts, password, store): (FakeAccounts, _, FakeStore) = Default::default();
        accounts.create("alice", "", "").unwrap();
        store.save(NEW_SID, "stored").unwrap();
        let cred =
            new_account_credential("alice", FakeDirectory(None), &accounts, &password, &store);

        assert_eq!(sign_in(&cred).as_deref(), Some("stored"));
        assert_eq!(accounts.created.lock().unwrap().len(), 1);
    }

    /// Else signing in as an authentik user called "Administrator" would take over
    /// the built-in one, which has no tile of its own.
    #[test]
    fn an_account_not_set_up_here_is_never_taken_over() {
        let (accounts, password, store): (FakeAccounts, FakePassword, _) = Default::default();
        accounts
            .existing
            .lock()
            .unwrap()
            .insert("Administrator".to_string(), NEW_SID.to_string());
        let cred = new_account_credential(
            "Administrator",
            FakeDirectory(Some("Mallory")),
            &accounts,
            &password,
            &store,
        );

        assert!(submit(&cred).is_none());
        assert!(password.state().resets.is_empty());
        assert!(accounts.created.lock().unwrap().is_empty());
    }

    #[test]
    fn no_account_is_created_when_refused_or_unusable() {
        for (username, directory) in [
            ("alice", FakeDirectory(None)),
            ("alice@example.com", FakeDirectory(Some("Alice"))),
            ("AK-WCP-Browser", FakeDirectory(Some("Mallory"))),
        ] {
            let (accounts, password, store) = Default::default();
            let cred = new_account_credential(username, directory, &accounts, &password, &store);

            assert!(submit(&cred).is_none(), "{username}");
            assert!(accounts.created.lock().unwrap().is_empty(), "{username}");
        }
    }

    /// `COMPUTER\alice` is a Windows account name; authentik would not
    /// recognize the person by it.
    #[test]
    fn a_local_tile_hints_the_username_without_the_computer_name() {
        let flow = FakeAuthFlow::completed("alice");
        let cred = credential_for(
            r"COMPUTER\alice",
            true,
            &flow,
            &FakePassword::default(),
            &FakeStore::default(),
        );

        connect(&cred);

        assert_eq!(flow.hints(), vec![Some("alice".to_string())]);
    }

    #[test]
    fn a_domain_tile_hints_the_qualified_username() {
        let flow = FakeAuthFlow::completed("alice@example.com");
        let cred = credential_for(
            "alice@example.com",
            false,
            &flow,
            &FakePassword::default(),
            &FakeStore::default(),
        );

        connect(&cred);

        assert_eq!(flow.hints(), vec![Some("alice@example.com".to_string())]);
    }

    /// LogonUI can hand over a user with no qualified name at all.
    #[test]
    fn a_tile_with_no_username_sends_no_hint() {
        let flow = FakeAuthFlow::completed("");
        let cred = credential_for(
            "",
            false,
            &flow,
            &FakePassword::default(),
            &FakeStore::default(),
        );

        connect(&cred);

        assert_eq!(flow.hints(), vec![None]);
    }

    #[test]
    fn local_user_matches_on_username_portion_only() {
        assert!(usernames_match("alice", r"COMPUTER\alice", true));
        assert!(usernames_match("Alice", r"COMPUTER\alice", true));
        assert!(!usernames_match("bob", r"COMPUTER\alice", true));
    }

    #[test]
    fn domain_user_matches_full_qualified_name() {
        assert!(usernames_match(
            "alice@example.com",
            "alice@example.com",
            false
        ));
        assert!(!usernames_match("alice", "alice@example.com", false));
    }
}
