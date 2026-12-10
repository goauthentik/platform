use libc::{getegid, geteuid, getgid, getuid};

#[expect(unsafe_code, reason = "libc id getters")]
pub fn log_hook(name: &str) {
    let pid = std::process::id();
    let parent_pid = std::os::unix::process::parent_id();
    // SAFETY: getuid/getgid/geteuid/getegid take no arguments, always succeed and
    // only read process credentials.
    let (uid, gid, euid, eff_gid) = unsafe { (getuid(), getgid(), geteuid(), getegid()) };
    log::debug!(
        "{name}, pid: {pid}, ppid: {parent_pid}, uid/gid: {uid}:{gid}, euid/egid: {euid}:{eff_gid}"
    );
}
