use authentik_client::models::{DeviceFactsOsFamily, OperatingSystemRequest};
use eyre::Result;
use serde::Deserialize;

use crate::query::{non_empty, query_named};

fn family() -> Result<DeviceFactsOsFamily> {
    if cfg!(target_os = "linux") {
        Ok(DeviceFactsOsFamily::Linux)
    } else if cfg!(target_os = "macos") {
        Ok(DeviceFactsOsFamily::MacOs)
    } else if cfg!(target_os = "windows") {
        Ok(DeviceFactsOsFamily::Windows)
    } else if cfg!(target_os = "ios") {
        Ok(DeviceFactsOsFamily::IOs)
    } else if cfg!(target_os = "android") {
        Ok(DeviceFactsOsFamily::Android)
    } else {
        crate::util::unsupported_platform("os")
    }
}

#[derive(Deserialize)]
struct OsVersionRow {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
}

// Map rust's arch to go's arch for compat
fn go_style_arch() -> String {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "loongarch64" => "loong64",
        "powerpc64" => "ppc64",
        other => other,
    }
    .to_owned()
}

/// sysinfo reports the kernel (`Darwin`) as the name on iOS.
#[cfg(target_os = "ios")]
fn native_name_version() -> (Option<String>, Option<String>) {
    (Some("iOS".to_owned()), sysinfo::System::os_version().ok())
}

#[cfg(target_os = "android")]
fn native_name_version() -> (Option<String>, Option<String>) {
    (
        Some("Android".to_owned()),
        crate::mobile::property(c"ro.build.version.release"),
    )
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn native_name_version() -> (Option<String>, Option<String>) {
    (
        sysinfo::System::name().ok(),
        sysinfo::System::os_version().ok(),
    )
}

pub fn gather() -> Result<OperatingSystemRequest> {
    // Falls back to sysinfo when osquery is unavailable or not compiled in.
    let row = query_named::<OsVersionRow>("os_version")
        .ok()
        .and_then(|rows| rows.into_iter().next());
    let (name, version) = match row {
        Some(row) => (non_empty(row.name), non_empty(row.version)),
        None => native_name_version(),
    };
    Ok(OperatingSystemRequest {
        family: family()?,
        name,
        version,
        arch: Some(go_style_arch()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_produces_name_and_version() {
        let os = gather().unwrap();
        assert!(os.name.is_some());
        assert!(os.version.is_some());
    }
}
