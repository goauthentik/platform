//! Code signatures via the Security framework, app names and icons via
//! `AppKit`, and process identity via `proc_pidinfo`.

use std::{ffi::c_void, path::PathBuf};

use base64::Engine as _;
use core_foundation::{
    array::CFArray,
    base::{CFType, TCFType as _},
    data::CFData,
    dictionary::CFDictionary,
    string::{CFString, CFStringRef},
};
use core_foundation_sys::dictionary::CFDictionaryRef;
use objc2::{AnyThread as _, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
use objc2_foundation::{NSBundle, NSDictionary, NSFileManager, NSPoint, NSRect, NSSize, NSString};
use security_framework::{
    certificate::SecCertificate,
    os::macos::code_signing::{Flags, GuestAttributes, SecCode},
};
use security_framework_sys::code_signing::SecCodeCheckValidity;
use sysinfo::{Pid, Process};

use super::{CallerApp, CodeSignature, Ident};

/// `kSecCSSigningInformation`: include the certificate chain and team id.
const SIGNING_INFORMATION: u32 = 1 << 1;

/// Icon edge in pixels (32pt at 2x).
const ICON_SIZE: f64 = 64.0;

#[link(name = "Security", kind = "framework")]
#[expect(unsafe_code, reason = "Security.framework functions and constants")]
unsafe extern "C" {
    fn SecCodeCopySigningInformation(
        code: *const c_void,
        flags: u32,
        info: *mut CFDictionaryRef,
    ) -> i32;
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    static kSecCodeInfoCertificates: CFStringRef;
}

/// Signature of the running process, as the kernel sees it. With an audit
/// token this is exactly the process that connected, even if its pid was
/// reused since.
#[expect(unsafe_code, reason = "Security.framework FFI")]
pub(crate) fn signature(pid: u32, audit_token: Option<[u32; 8]>) -> Option<CodeSignature> {
    let mut attrs = GuestAttributes::new();
    let token_bytes: Option<Vec<u8>> =
        audit_token.map(|t| t.iter().flat_map(|v| v.to_ne_bytes()).collect());
    let token_data = token_bytes.as_deref().map(CFData::from_buffer);
    match &token_data {
        Some(data) => attrs.set_audit_token(data.as_concrete_TypeRef()),
        None => attrs.set_pid(pid.cast_signed()),
    }
    // The misspelling is security-framework's.
    // cspell:disable-next-line
    let code = SecCode::copy_guest_with_attribues(None, &attrs, Flags::NONE).ok()?;
    // Default flags: dynamic flags don't take the static ones like
    // kSecCSDoNotValidateResources (errSecCSInvalidFlags). ~7ms for a full app.
    // SAFETY: `code` is a valid `SecCode` for the call; a null requirement is allowed.
    let valid =
        unsafe { SecCodeCheckValidity(code.as_concrete_TypeRef(), 0, std::ptr::null_mut()) }
            == 0_i32;
    let mut sig = CodeSignature {
        valid,
        ..Default::default()
    };

    let mut info: CFDictionaryRef = std::ptr::null();
    // SAFETY: `code` is a valid `SecCode` and `info` a valid out-pointer.
    let status = unsafe {
        SecCodeCopySigningInformation(code.as_CFTypeRef(), SIGNING_INFORMATION, &raw mut info)
    };
    if status != 0_i32 || info.is_null() {
        return Some(sig);
    }
    // SAFETY: `info` is non-null and a +1 reference from a Copy function, which we take over.
    let info: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(info) };
    let string = |key: CFStringRef| {
        // SAFETY: `key` is one of Security.framework's static `CFString` constants.
        let key = unsafe { CFString::wrap_under_get_rule(key) };
        info.find(&key)
            .and_then(|v| v.downcast::<CFString>())
            .map(|s| s.to_string())
    };
    // SAFETY: immutable constant exported by Security.framework.
    sig.identifier = string(unsafe { kSecCodeInfoIdentifier });
    // SAFETY: immutable constant exported by Security.framework.
    sig.team_id = string(unsafe { kSecCodeInfoTeamIdentifier });
    // SAFETY: immutable `CFString` constant exported by Security.framework.
    let certs_key = unsafe { CFString::wrap_under_get_rule(kSecCodeInfoCertificates) };
    sig.signer = info
        .find(&certs_key)
        .and_then(|v| v.downcast::<CFArray>())
        .and_then(|certs| {
            // Leaf first; the array holds `SecCertificateRef`s.
            let leaf = *certs.get(0)?;
            Some(
                // SAFETY: the certificates array holds `SecCertificateRef`s it keeps alive;
                // the get rule retains the leaf for the wrapper.
                unsafe {
                    SecCertificate::wrap_under_get_rule(
                        leaf.cast_mut()
                            .cast::<security_framework_sys::base::OpaqueSecCertificateRef>(),
                    )
                }
                .subject_summary(),
            )
        });
    Some(sig)
}

/// Display name, bundle id and icon of an `.app` bundle.
pub(crate) fn app(pid: u32, bundle: PathBuf) -> CallerApp {
    autoreleasepool(|_| {
        let path = NSString::from_str(&bundle.to_string_lossy());
        let name = NSFileManager::defaultManager()
            .displayNameAtPath(&path)
            .to_string();
        let bundle_id = NSBundle::bundleWithPath(&path)
            .and_then(|b| b.bundleIdentifier())
            .map(|id| id.to_string());
        let icon = super::cached_icon(&bundle.to_string_lossy(), || icon_png(&path));
        CallerApp {
            pid,
            name: name.trim_end_matches(".app").to_owned(),
            path: bundle,
            bundle_id,
            icon,
        }
    })
}

#[expect(unsafe_code, reason = "AppKit image FFI")]
fn icon_png(path: &NSString) -> Option<String> {
    let image = NSWorkspace::sharedWorkspace().iconForFile(path);
    let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(ICON_SIZE, ICON_SIZE));
    // SAFETY: `rect` is a valid `NSRect` for the duration of the call.
    let cg = unsafe { image.CGImageForProposedRect_context_hints(&raw mut rect, None, None) }?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
    // SAFETY: `PNG` with an empty properties dictionary is a valid request.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png.to_vec())
    ))
}

/// Parent, start time, owner and unique ids from the kernel. Unlike sysinfo
/// this also works for other users' processes, e.g. the setuid `login` under
/// a terminal: the full BSD info is refused there, but the short one (no
/// start time) and the unique ids aren't. `p` is sysinfo's view, if it has one.
pub(crate) fn ident(pid: u32, p: Option<&Process>) -> Ident {
    let uniq = uniq_info(pid);
    let (parent, start, uid) = match full_bsd_info(pid) {
        Some(i) => (Some(i.pbi_ppid), i.pbi_start_tvsec, Some(i.pbi_uid)),
        None => match short_bsd_info(pid) {
            Some(i) => (Some(i.pbsi_ppid), 0, Some(i.pbsi_uid)),
            None => (
                p.and_then(Process::parent).map(Pid::as_u32),
                p.map_or(0, Process::start_time),
                p.and_then(Process::user_id).map(|u| **u),
            ),
        },
    };
    Ident {
        parent,
        start,
        unique_id: uniq.map(|u| u.unique_id),
        parent_unique_id: uniq.map(|u| u.parent_unique_id),
        pid_version: uniq.map(|u| u.pid_version),
        orig_parent_pid_version: uniq.map(|u| u.orig_parent_pid_version),
        user_id: uid.map(|u| u.to_string()),
    }
}

/// Version of `pid`, bumped on exec and pid reuse; the audit token's `val[7]`.
pub(crate) fn pid_version(pid: u32) -> Option<u32> {
    uniq_info(pid).map(|u| u.pid_version.cast_unsigned())
}

/// `struct proc_uniqidentifierinfo` (`sys/proc_info.h`, private, not in libc).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct UniqIdentifierInfo {
    uuid: [u8; 16],
    unique_id: u64,
    parent_unique_id: u64,
    pid_version: i32,
    orig_parent_pid_version: i32,
    _reserved: [u64; 2],
}

const PROC_PIDUNIQIDENTIFIERINFO: i32 = 17;

/// `proc_pidinfo` into a plain C struct; `None` unless it filled all of it.
#[expect(unsafe_code, reason = "proc_pidinfo FFI")]
fn pidinfo<T: Copy>(pid: u32, flavor: i32, mut out: T) -> Option<T> {
    let size = i32::try_from(size_of::<T>()).ok()?;
    // SAFETY: `out` is a writable `T` of exactly `size` bytes.
    let rc = unsafe {
        libc::proc_pidinfo(
            pid.cast_signed(),
            flavor,
            0,
            (&raw mut out).cast::<c_void>(),
            size,
        )
    };
    (rc == size).then_some(out)
}

fn uniq_info(pid: u32) -> Option<UniqIdentifierInfo> {
    pidinfo(
        pid,
        PROC_PIDUNIQIDENTIFIERINFO,
        UniqIdentifierInfo::default(),
    )
}

#[expect(unsafe_code, reason = "zeroed C struct")]
fn full_bsd_info(pid: u32) -> Option<libc::proc_bsdinfo> {
    // SAFETY: `proc_bsdinfo` is plain C data for which all-zero is a valid value.
    pidinfo(pid, libc::PROC_PIDTBSDINFO, unsafe { std::mem::zeroed() })
}

#[expect(unsafe_code, reason = "zeroed C struct")]
fn short_bsd_info(pid: u32) -> Option<libc::proc_bsdshortinfo> {
    // SAFETY: `proc_bsdshortinfo` is plain C data for which all-zero is a valid value.
    pidinfo(pid, libc::PROC_PIDT_SHORTBSDINFO, unsafe {
        std::mem::zeroed()
    })
}
