//! Device details iOS and Android only expose through platform APIs, not osquery or sysinfo.

/// The device model identifier, e.g. `iPhone15,4` (sysinfo's `hw.model` is the board, `D83AP`).
#[cfg(target_os = "ios")]
#[expect(unsafe_code, reason = "sysctlbyname FFI")]
pub(crate) fn model() -> Option<String> {
    let mut buf = [0_u8; 64];
    let mut len = buf.len();
    // SAFETY: `buf` is writable for `len` bytes and the name is NUL-terminated.
    let ret = unsafe {
        libc::sysctlbyname(
            c"hw.machine".as_ptr(),
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0_usize,
        )
    };
    if ret != 0_i32 {
        return None;
    }
    let s = std::ffi::CStr::from_bytes_until_nul(&buf)
        .ok()?
        .to_str()
        .ok()?;
    crate::query::non_empty(s.to_owned())
}

#[cfg(target_os = "ios")]
#[expect(clippy::unnecessary_wraps, reason = "signature shared with Android")]
pub(crate) fn manufacturer() -> Option<String> {
    Some("Apple".to_owned())
}

/// An Android system property, e.g. `ro.product.model`.
#[cfg(target_os = "android")]
#[expect(unsafe_code, reason = "__system_property_get FFI")]
pub(crate) fn property(name: &std::ffi::CStr) -> Option<String> {
    let mut buf = [0_u8; libc::PROP_VALUE_MAX as usize];
    // SAFETY: `buf` is PROP_VALUE_MAX bytes, the most the call writes, and `name` is
    // NUL-terminated.
    let len = unsafe { libc::__system_property_get(name.as_ptr(), buf.as_mut_ptr().cast()) };
    let len = usize::try_from(len).ok()?;
    let s = std::str::from_utf8(buf.get(..len)?).ok()?;
    crate::query::non_empty(s.to_owned())
}

#[cfg(target_os = "android")]
pub(crate) fn model() -> Option<String> {
    property(c"ro.product.model")
}

#[cfg(target_os = "android")]
pub(crate) fn manufacturer() -> Option<String> {
    property(c"ro.product.manufacturer")
}

/// Addresses of the interfaces that are up and have a link-layer address, by interface name, as
/// `(address, prefix length)`. Like sysinfo on macOS, that leaves out tunnels (`utun*`, `ipsec*`,
/// cellular `pdp_ip*`), whose system-internal ULAs aren't the device's address. sysinfo doesn't
/// support network interfaces on iOS.
#[cfg(target_os = "ios")]
#[expect(unsafe_code, reason = "getifaddrs FFI")]
pub(crate) fn interface_addresses()
-> eyre::Result<std::collections::BTreeMap<String, Vec<(std::net::IpAddr, u32)>>> {
    let mut head = std::mem::MaybeUninit::<*mut libc::ifaddrs>::uninit();
    // SAFETY: getifaddrs only writes the list head; it's freed below.
    if unsafe { libc::getifaddrs(head.as_mut_ptr()) } != 0_i32 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: getifaddrs succeeded, so it wrote the head.
    let head = unsafe { head.assume_init() };
    let mut out = std::collections::BTreeMap::<String, Vec<_>>::new();
    let mut linked = std::collections::BTreeSet::new();
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: `cur` is a node of the list getifaddrs returned, which lives until freed.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_flags & libc::IFF_UP.cast_unsigned() == 0_u32 {
            continue;
        }
        // SAFETY: the name is NUL-terminated.
        let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: the list's sockaddrs are valid or null.
        if unsafe { has_link_address(ifa.ifa_addr) } {
            linked.insert(name.clone());
        }
        // SAFETY: as above.
        let Some(addr) = (unsafe { ip_of(ifa.ifa_addr) }) else {
            continue;
        };
        // SAFETY: as above.
        let prefix = unsafe { prefix_of(ifa.ifa_netmask, addr) };
        out.entry(name).or_default().push((addr, prefix));
    }
    // SAFETY: `head` came from getifaddrs and isn't used after this.
    unsafe { libc::freeifaddrs(head) }
    out.retain(|name, _| linked.contains(name));
    Ok(out)
}

/// # Safety
/// `sa` must be null or point to a valid sockaddr.
#[cfg(target_os = "ios")]
#[expect(unsafe_code, reason = "reads a sockaddr")]
unsafe fn has_link_address(sa: *const libc::sockaddr) -> bool {
    // SAFETY: non-null and valid per the caller; the family says it's a sockaddr_dl.
    unsafe {
        !sa.is_null()
            && i32::from((*sa).sa_family) == libc::AF_LINK
            && sa.cast::<libc::sockaddr_dl>().read_unaligned().sdl_alen > 0
    }
}

/// # Safety
/// `sa` must be null or point to a valid sockaddr.
#[cfg(target_os = "ios")]
#[expect(unsafe_code, reason = "reads a sockaddr")]
unsafe fn ip_of(sa: *const libc::sockaddr) -> Option<std::net::IpAddr> {
    if sa.is_null() {
        return None;
    }
    // SAFETY: non-null and valid per the caller; the family says which struct it is.
    unsafe {
        match i32::from((*sa).sa_family) {
            libc::AF_INET => {
                let sin = sa.cast::<libc::sockaddr_in>().read_unaligned();
                Some(std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)).into())
            }
            libc::AF_INET6 => {
                let sin6 = sa.cast::<libc::sockaddr_in6>().read_unaligned();
                Some(std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr).into())
            }
            _ => None,
        }
    }
}

/// Prefix length of the netmask `sa` for `addr`. Darwin doesn't always set the netmask's family,
/// so it's read as `addr`'s.
///
/// # Safety
/// `sa` must be null or point to a sockaddr at least as large as `addr`'s family's.
#[cfg(target_os = "ios")]
#[expect(unsafe_code, reason = "reads a sockaddr")]
unsafe fn prefix_of(sa: *const libc::sockaddr, addr: std::net::IpAddr) -> u32 {
    if sa.is_null() {
        return if addr.is_ipv4() { 32 } else { 128 };
    }
    // SAFETY: non-null and large enough per the caller.
    unsafe {
        if addr.is_ipv4() {
            sa.cast::<libc::sockaddr_in>()
                .read_unaligned()
                .sin_addr
                .s_addr
                .count_ones()
        } else {
            u128::from_be_bytes(
                sa.cast::<libc::sockaddr_in6>()
                    .read_unaligned()
                    .sin6_addr
                    .s6_addr,
            )
            .count_ones()
        }
    }
}
