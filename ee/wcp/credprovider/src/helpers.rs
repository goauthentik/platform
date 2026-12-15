//! Credential packing: the buffer `GetSerialization` hands back to `LogonUI`, and
//! the random local-account password bridging a completed browser sign-in into
//! a real Windows logon.
#![expect(unsafe_code, reason = "credential packing FFI")]

use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_OUTOFMEMORY},
        Security::{
            Authentication::Identity::{
                KERB_INTERACTIVE_UNLOCK_LOGON, KerbInteractiveLogon, KerbWorkstationUnlockLogon,
                LSA_UNICODE_STRING,
            },
            Credentials::{
                CRED_PACK_FLAGS, CRED_PACK_ID_PROVIDER_CREDENTIALS,
                CRED_PACK_PROTECTED_CREDENTIALS, CredPackAuthenticationBufferW,
            },
            Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
        },
        System::Com::CoTaskMemAlloc,
        UI::Shell::{CPUS_UNLOCK_WORKSTATION, CREDENTIAL_PROVIDER_USAGE_SCENARIO},
    },
    core::{PCWSTR, PWSTR},
};

const WIN_PASS_LEN: usize = 50;

/// Throwaway local-account credential, submitted immediately via `Negotiate`
/// and never shown to or typed by the user.
///
/// Errors rather than falling back: `buf` starts zeroed, so a discarded RNG
/// failure yields the fixed string `"AAAA…"` — which `GetSerialization` would
/// then set as the account's real Windows password.
pub(crate) fn generate_random_password() -> windows::core::Result<String> {
    const CHARSET: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#$%^&*";
    let mut buf = [0_u8; WIN_PASS_LEN];
    // SAFETY: `buf` is a writable buffer whose length the binding passes along.
    let status = unsafe { BCryptGenRandom(None, &mut buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.0 != 0_i32 {
        return Err(status.into());
    }
    Ok(buf
        .iter()
        .filter_map(|&b| {
            CHARSET
                .get(usize::from(b) % CHARSET.len())
                .copied()
                .map(char::from)
        })
        .collect())
}

/// Flat `KERB_INTERACTIVE_UNLOCK_LOGON` for a local account, laid out as
/// `[header][domain][username][password]` in UTF-16.
///
/// Each `LSA_UNICODE_STRING.Buffer` holds a byte offset from the start of the
/// allocation rather than a real pointer; `LogonUI` patches them before passing
/// the buffer to LSA, and frees the result with `CoTaskMemFree`.
pub(crate) fn pack_kerb_interactive_unlock_logon(
    domain: &str,
    username: &str,
    password: &str,
    cpus: CREDENTIAL_PROVIDER_USAGE_SCENARIO,
) -> windows::core::Result<(*mut u8, u32)> {
    let parts: [Vec<u16>; 3] = [domain, username, password].map(|s| s.encode_utf16().collect());
    let header_size = size_of::<KERB_INTERACTIVE_UNLOCK_LOGON>();
    let total = header_size + parts.iter().map(|p| p.len() * 2).sum::<usize>();
    // What `LSA_UNICODE_STRING` and the returned size can carry, checked before
    // allocating so nothing needs freeing on the way out.
    let total_u32 = u32::try_from(total).map_err(|_| E_INVALIDARG)?;
    let [domain_bytes, username_bytes, password_bytes] = parts
        .each_ref()
        .map(|wide| u16::try_from(wide.len() * 2).map_err(|_| E_INVALIDARG));
    let lengths = [domain_bytes?, username_bytes?, password_bytes?];

    // SAFETY: plain allocation; the result is checked for null below.
    let raw = unsafe { CoTaskMemAlloc(total) };
    let buf = raw.cast::<u8>();
    if buf.is_null() {
        return Err(windows::core::Error::from(E_OUTOFMEMORY));
    }

    // SAFETY: `buf` holds `total` bytes: the header plus every part, which are
    // copied in back to back so `offset + bytes` never passes the end, and
    // cannot overlap the source vectors. `CoTaskMemAlloc` memory is aligned for
    // any fundamental type, so the header can be written in place.
    unsafe {
        std::ptr::write_bytes(buf, 0, total);

        let mut offset = header_size;
        let mut packed = [LSA_UNICODE_STRING::default(); 3];
        for ((wide, length), slot) in parts.iter().zip(lengths).zip(&mut packed) {
            let bytes = usize::from(length);
            std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), buf.add(offset), bytes);
            *slot = LSA_UNICODE_STRING {
                Length: length,
                MaximumLength: length,
                Buffer: PWSTR(std::ptr::without_provenance_mut(offset)),
            };
            offset += bytes;
        }
        let [domain, username, password] = packed;

        let kil = &mut (*raw.cast::<KERB_INTERACTIVE_UNLOCK_LOGON>()).Logon;
        kil.MessageType = if cpus == CPUS_UNLOCK_WORKSTATION {
            KerbWorkstationUnlockLogon
        } else {
            KerbInteractiveLogon
        };
        kil.LogonDomainName = domain;
        kil.UserName = username;
        kil.Password = password;
    }

    Ok((buf, total_u32))
}

/// The shape `LogonUI` expects for accounts that do not resolve as local Windows
/// users.
pub(crate) fn pack_authentication_buffer(
    username: &str,
    password: &str,
) -> windows::core::Result<(*mut u8, u32)> {
    let username_wide = crate::syscalls::wide(username);
    let password_wide = crate::syscalls::wide(password);
    let flags =
        CRED_PACK_FLAGS(CRED_PACK_PROTECTED_CREDENTIALS.0 | CRED_PACK_ID_PROVIDER_CREDENTIALS.0);

    let mut size = 0_u32;
    // SAFETY: both strings are NUL-terminated and outlive the call; with no
    // output buffer this only reports the size needed into `size`.
    unsafe {
        let _ = CredPackAuthenticationBufferW(
            flags,
            PCWSTR(username_wide.as_ptr()),
            PCWSTR(password_wide.as_ptr()),
            None,
            &raw mut size,
        );
    }
    if size == 0 {
        return Err(windows::core::Error::from(E_OUTOFMEMORY));
    }

    let alloc_size = usize::try_from(size).map_err(|_| E_OUTOFMEMORY)?;
    // SAFETY: plain allocation; the result is checked for null below.
    let buf = unsafe { CoTaskMemAlloc(alloc_size) }.cast::<u8>();
    if buf.is_null() {
        return Err(windows::core::Error::from(E_OUTOFMEMORY));
    }

    // SAFETY: as above, and `buf` is a non-null allocation of the `size` bytes
    // the first call asked for.
    let packed = unsafe {
        CredPackAuthenticationBufferW(
            flags,
            PCWSTR(username_wide.as_ptr()),
            PCWSTR(password_wide.as_ptr()),
            Some(buf),
            &raw mut size,
        )
    };
    packed?;
    Ok((buf, size))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use windows::Win32::UI::Shell::CPUS_LOGON;

    use super::*;

    /// Reads back an `LSA_UNICODE_STRING` whose `Buffer` field is a byte
    /// offset into `base` rather than a real pointer, matching the packed
    /// layout.
    unsafe fn read_offset_string(base: *const u8, s: &LSA_UNICODE_STRING) -> String {
        let offset = s.Buffer.0 as usize;
        let len_u16 = s.Length as usize / 2;
        unsafe {
            let ptr = base.add(offset) as *const u16;
            let slice = std::slice::from_raw_parts(ptr, len_u16);
            String::from_utf16_lossy(slice)
        }
    }

    #[test]
    fn kerb_pack_round_trips_domain_username_password() {
        let test_password = "test-password";
        let (buf, len) =
            pack_kerb_interactive_unlock_logon("WORKGROUP", "alice", test_password, CPUS_LOGON)
                .unwrap();

        unsafe {
            let kiul = buf as *const KERB_INTERACTIVE_UNLOCK_LOGON;
            let kil = &(*kiul).Logon;
            assert_eq!(kil.MessageType, KerbInteractiveLogon);
            assert_eq!(read_offset_string(buf, &kil.LogonDomainName), "WORKGROUP");
            assert_eq!(read_offset_string(buf, &kil.UserName), "alice");
            assert_eq!(read_offset_string(buf, &kil.Password), test_password);

            let header_size = std::mem::size_of::<KERB_INTERACTIVE_UNLOCK_LOGON>();
            let expected_len = header_size + (9 + 5 + 13) * 2;
            assert_eq!(len as usize, expected_len);

            windows::Win32::System::Com::CoTaskMemFree(Some(buf as *const _));
        }
    }

    #[test]
    fn kerb_pack_uses_unlock_message_type_for_unlock_scenario() {
        let test_password = "test-password";
        let (buf, _) = pack_kerb_interactive_unlock_logon(
            "WORKGROUP",
            "alice",
            test_password,
            CPUS_UNLOCK_WORKSTATION,
        )
        .unwrap();
        unsafe {
            let kiul = buf as *const KERB_INTERACTIVE_UNLOCK_LOGON;
            assert_eq!((*kiul).Logon.MessageType, KerbWorkstationUnlockLogon);
            windows::Win32::System::Com::CoTaskMemFree(Some(buf as *const _));
        }
    }

    #[test]
    fn random_password_meets_length_and_charset() {
        let pw = generate_random_password().unwrap();
        assert_eq!(pw.chars().count(), WIN_PASS_LEN);
        assert!(pw.chars().all(|c| c.is_ascii_graphic()));
        // Would hold for the all-zero buffer a discarded RNG failure leaves
        // behind, so pin that it is not one repeated character.
        assert!(
            pw.chars().collect::<std::collections::HashSet<_>>().len() > 1,
            "password should not be a constant run: {pw}"
        );
    }
}
