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

use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_NOTIMPL, FALSE},
        Storage::EnhancedStorage::PKEY_Identity_QualifiedUserName,
        System::Com::CoTaskMemAlloc,
        UI::Shell::{
            CPUS_CHANGE_PASSWORD, CPUS_CREDUI, CPUS_LOGON, CPUS_UNLOCK_WORKSTATION,
            CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION, CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR,
            CREDENTIAL_PROVIDER_USAGE_SCENARIO, ICredentialProvider, ICredentialProvider_Impl,
            ICredentialProviderCredential, ICredentialProviderEvents,
            ICredentialProviderSetUserArray, ICredentialProviderSetUserArray_Impl,
            ICredentialProviderUser, ICredentialProviderUserArray, Identity_LocalUserProvider,
        },
    },
    core::{BOOL, Ref, Result, implement},
};

use crate::{
    credential::{Credential, CredentialDeps},
    strings::take_pwstr,
    syscalls, tile,
};

#[implement(ICredentialProvider, ICredentialProviderSetUserArray)]
pub(crate) struct CredentialProvider {
    cpus: Mutex<CREDENTIAL_PROVIDER_USAGE_SCENARIO>,
    users: Mutex<Option<ICredentialProviderUserArray>>,
    credentials: Mutex<Option<Vec<ICredentialProviderCredential>>>,
}

impl CredentialProvider {
    pub(crate) fn new() -> Self {
        Self {
            cpus: Mutex::new(CPUS_LOGON),
            users: Mutex::new(None),
            credentials: Mutex::new(None),
        }
    }

    fn ensure_credentials_built(&self) {
        let mut credentials = self.credentials.lock().unwrap_or_else(|e| e.into_inner());
        if credentials.is_some() {
            return;
        }

        let users = self.users.lock().unwrap_or_else(|e| e.into_inner());
        let cpus = *self.cpus.lock().unwrap_or_else(|e| e.into_inner());
        let mut users_on_screen = Vec::new();
        let mut built = Vec::new();

        if let Some(array) = users.as_ref() {
            // SAFETY: `array` is a live user array `LogonUI` handed to `SetUserArray`.
            let count = unsafe { array.GetCount() }.unwrap_or(0);
            for i in 0..count {
                // SAFETY: as above, and `i` is below the count it reported.
                let Ok(user) = (unsafe { array.GetAt(i) }) else {
                    continue;
                };
                users_on_screen.push(user);
            }
        }

        // Nobody signs in as the service account, so its tile is for people who don't
        // have an account yet. Not listed, the same tile goes under "Other user".
        let service_sid = syscalls::account_sid(syscalls::SERVICE_ACCOUNT_NAME)
            .and_then(|sid| syscalls::sid_to_string(&sid))
            .ok();
        let mut service_listed = false;
        for user in &users_on_screen {
            // SAFETY: `user` is a live user from `LogonUI`'s user array.
            let sid = unsafe { user.GetSid() }.map_or_default(take_pwstr);
            if service_sid.as_ref() == Some(&sid) {
                service_listed = true;
            } else {
                built.push(credential_from_user(user, sid, cpus).into());
            }
        }
        // Unlocking is for the user who is already logged on.
        if let Some(service_sid) = service_sid
            && cpus != CPUS_UNLOCK_WORKSTATION
            && crate::sysd::shows_other_user_tile()
        {
            let sid = if service_listed {
                service_sid
            } else {
                String::new()
            };
            log::info!("showing the other user tile (service account listed: {service_listed})");
            built.push(Credential::for_new_accounts(sid, cpus, CredentialDeps::new(cpus)).into());
        }

        *credentials = Some(built);
    }
}

fn credential_from_user(
    user: &ICredentialProviderUser,
    sid: String,
    cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
) -> Credential {
    // SAFETY: `user` is a live user from `LogonUI`'s user array.
    let is_local_user = unsafe { user.GetProviderID() }
        .is_ok_and(|provider| provider == Identity_LocalUserProvider);
    let key = std::ptr::from_ref(&PKEY_Identity_QualifiedUserName);
    // SAFETY: as above, and `key` points at a static `PROPERTYKEY`.
    let qualified_username = unsafe { user.GetStringValue(key) }.map_or_default(take_pwstr);
    Credential::new(
        sid,
        qualified_username,
        is_local_user,
        cpus,
        CredentialDeps::new(cpus),
    )
}

impl ICredentialProvider_Impl for CredentialProvider_Impl {
    fn SetUsageScenario(
        &self,
        cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
        _dwflags: u32,
    ) -> Result<()> {
        let caps = match crate::sysd::sys_caps() {
            Ok(c) => c,
            Err(e) => {
                log::warn!("sys_caps failed: {e}");
                return Err(E_NOTIMPL.into());
            }
        };
        if !caps.interactive_auth_available {
            log::info!("interactive auth not available, not showing credential UI");
            return Err(E_NOTIMPL.into());
        }

        let result = match cpus {
            CPUS_LOGON | CPUS_UNLOCK_WORKSTATION => Ok(()),
            CPUS_CREDUI if caps.debug => Ok(()),
            CPUS_CREDUI | CPUS_CHANGE_PASSWORD => Err(E_NOTIMPL.into()),
            _ => Err(E_INVALIDARG.into()),
        };
        if result.is_ok() {
            *self.cpus.lock().unwrap_or_else(|e| e.into_inner()) = cpus;
            *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        result
    }

    fn SetSerialization(
        &self,
        _pcpcs: *const CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Advise(
        &self,
        _pcpe: Ref<'_, ICredentialProviderEvents>,
        _upadvisecontext: usize,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnAdvise(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetFieldDescriptorCount(&self) -> Result<u32> {
        Ok(tile::field_count())
    }

    fn GetFieldDescriptorAt(
        &self,
        dwindex: u32,
    ) -> Result<*mut CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR> {
        let descriptor = tile::field_descriptor_at(dwindex)?;
        // SAFETY: plain allocation; the result is checked for null below.
        let ptr = unsafe { CoTaskMemAlloc(size_of::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>()) }
            .cast::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>();
        if ptr.is_null() {
            return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into());
        }
        // SAFETY: `ptr` is a non-null, suitably aligned allocation sized for one
        // descriptor; `LogonUI` takes ownership and frees it.
        unsafe {
            std::ptr::write(ptr, descriptor);
        }
        Ok(ptr)
    }

    fn GetCredentialCount(
        &self,
        pdwcount: *mut u32,
        pdwdefault: *mut u32,
        pbautologonwithdefault: *mut BOOL,
    ) -> Result<()> {
        self.ensure_credentials_built();
        let count = self
            .credentials
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, Vec::len);
        // SAFETY: `LogonUI` passes valid, writable out-parameters.
        unsafe {
            *pdwcount = u32::try_from(count).unwrap_or(u32::MAX);
            *pdwdefault = u32::MAX;
            *pbautologonwithdefault = FALSE;
        }
        Ok(())
    }

    fn GetCredentialAt(&self, dwindex: u32) -> Result<ICredentialProviderCredential> {
        self.ensure_credentials_built();
        self.credentials
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|c| c.get(usize::try_from(dwindex).ok()?).cloned())
            .ok_or_else(|| E_INVALIDARG.into())
    }
}

impl ICredentialProviderSetUserArray_Impl for CredentialProvider_Impl {
    fn SetUserArray(&self, users: Ref<'_, ICredentialProviderUserArray>) -> Result<()> {
        *self.users.lock().unwrap_or_else(|e| e.into_inner()) = users.as_ref().cloned();
        *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }
}
