//! Who may use a [`SocketPermMode::Admin`](super::SocketPermMode::Admin)
//! socket on macOS.
//!
//! Linux and Windows reach sysd's CTRL socket through an elevated relay
//! (`net::elevate`). macOS needs no relay: the socket is world-connectable and
//! sysd admits root, plus our own signed desktop app when it runs as an admin
//! user. Hardened runtime keeps other processes from injecting into the app,
//! and the kernel ties the signature to the connecting process via its audit
//! token, so this identifies the caller rather than a file on disk.

use core_foundation::{base::TCFType as _, data::CFData};
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement,
};

use super::creds::ProcCredentials;

/// Developer ID builds of the desktop app; the dev identifier is what
/// `vpkg/macos/Makefile` sets for `DEV_BUILD=1`. `anchor apple generic` limits
/// the team id check to Apple-issued certificates.
const DESKTOP_REQUIREMENT: &str = r#"anchor apple generic and certificate leaf[subject.OU] = "232G855Y8N" and (identifier "io.goauthentik.platform.agent" or identifier "io.goauthentik.platform.dev.agent")"#;

/// The local `admin` group.
const ADMIN_GID: libc::gid_t = 80;

/// Whether `peer` may use an admin socket. Blocking: checking a signature
/// takes a few milliseconds.
pub(super) fn admit(peer: &ProcCredentials) -> bool {
    match peer.uid() {
        Some(0) => true,
        Some(uid) => is_admin(uid) && is_desktop_app(peer.audit_token()),
        None => false,
    }
}

fn is_desktop_app(audit_token: Option<[u32; 8]>) -> bool {
    let Some(token) = audit_token else {
        return false;
    };
    let token: Vec<u8> = token.iter().flat_map(|v| v.to_ne_bytes()).collect();
    let token = CFData::from_buffer(&token);
    let mut attrs = GuestAttributes::new();
    attrs.set_audit_token(token.as_concrete_TypeRef());
    let Ok(requirement) = DESKTOP_REQUIREMENT.parse::<SecRequirement>() else {
        tracing::error!("invalid desktop app code requirement");
        return false;
    };
    // The misspelling is security-framework's.
    // cspell:disable-next-line
    SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE)
        .and_then(|code| code.check_validity(Flags::NONE, &requirement))
        .is_ok()
}

#[expect(unsafe_code, reason = "membership FFI")]
unsafe extern "C" {
    fn mbr_uid_to_uuid(uid: libc::uid_t, uu: *mut u8) -> libc::c_int;
    fn mbr_gid_to_uuid(gid: libc::gid_t, uu: *mut u8) -> libc::c_int;
    fn mbr_check_membership(
        user: *const u8,
        group: *const u8,
        ismember: *mut libc::c_int,
    ) -> libc::c_int;
}

/// Membership via Directory Services, which unlike `getgrouplist` also sees
/// nested and directory (AD/LDAP) groups.
#[expect(unsafe_code, reason = "membership FFI")]
fn is_admin(uid: libc::uid_t) -> bool {
    let mut user = [0_u8; 16];
    let mut group = [0_u8; 16];
    let mut member: libc::c_int = 0;
    // SAFETY: each pointer is a live local; the UUID buffers are the 16 bytes
    // `uuid_t` is.
    unsafe {
        mbr_uid_to_uuid(uid, user.as_mut_ptr()) == 0
            && mbr_gid_to_uuid(ADMIN_GID, group.as_mut_ptr()) == 0
            && mbr_check_membership(user.as_ptr(), group.as_ptr(), &raw mut member) == 0
            && member == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_admitted() {
        assert!(admit(&ProcCredentials::new(None).with_uid(Some(0))));
    }

    #[test]
    fn unsigned_peer_is_rejected() {
        // This test binary isn't the signed desktop app, whoever runs it.
        let peer = ProcCredentials::new(None).with_uid(Some(501));
        assert!(!admit(&peer));
        assert!(!is_desktop_app(None));
    }

    #[test]
    fn requirement_parses() {
        assert!(DESKTOP_REQUIREMENT.parse::<SecRequirement>().is_ok());
    }
}
