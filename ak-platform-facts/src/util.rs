use eyre::Result;

pub(crate) fn attempt<T>(name: &str, f: impl FnOnce() -> Result<T>) -> Option<T> {
    match f() {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!("failed to gather {name} facts: {e:?}");
            None
        }
    }
}

/// Only reached on targets outside linux/macos/windows.
pub(crate) fn unsupported_platform<T>(subsystem: &str) -> Result<T> {
    eyre::bail!(
        "no {subsystem} implementation for platform {}",
        std::env::consts::OS
    )
}

/// Only used by Linux's native firewall detection and the Unix `zfs`
/// lookup, and Android's disk encryption check — dead code elsewhere.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", target_os = "android")),
    expect(
        dead_code,
        reason = "only used by Linux firewall detection, Unix zfs lookup and Android encryption"
    )
)]
pub(crate) fn run(cmd: &mut std::process::Command) -> Result<String> {
    let out = cmd.output()?;
    if !out.status.success() {
        eyre::bail!(
            "{:?} exited with {}: {}",
            cmd,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(String::from_utf8(out.stdout)?)
}
