#[cfg(feature = "osquery")]
pub mod disk;
#[cfg(feature = "osquery")]
pub mod group;
#[cfg(feature = "osquery")]
pub mod hardware;
pub mod mobile;
#[cfg(feature = "osquery")]
pub mod network;
#[cfg(feature = "osquery")]
pub mod os;
#[cfg(feature = "osquery")]
pub mod process;
#[cfg(feature = "osquery")]
mod query;
#[cfg(feature = "osquery")]
pub mod user;
#[cfg(feature = "osquery")]
mod util;
#[cfg(feature = "osquery")]
pub mod vendor;

#[cfg(feature = "osquery")]
pub use hardware::serial;

#[cfg(feature = "osquery")]
use std::collections::HashMap;

#[cfg(feature = "osquery")]
use authentik_client::models::DeviceFactsRequest;
#[cfg(feature = "osquery")]
use util::attempt;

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
    .to_string()
}

pub fn hostname() -> String {
    sysinfo::System::host_name().unwrap_or_default()
}

/// Each subsystem is attempted independently: a failure in one leaves
/// that section unset rather than failing the whole call.
#[cfg(feature = "osquery")]
pub fn gather() -> DeviceFactsRequest {
    // Namespaced so other vendors/agents can write their own top-level
    // keys into the same shared map.
    let mut vendor = HashMap::new();
    vendor.insert(
        "goauthentik.io/platform".to_string(),
        serde_json::to_value(vendor::gather()).unwrap_or_default(),
    );

    DeviceFactsRequest {
        hardware: Some(attempt("hardware", hardware::gather)),
        os: Some(attempt("os", os::gather)),
        network: Some(attempt("network", network::gather)),
        disks: Some(attempt("disks", disk::gather)),
        processes: Some(attempt("processes", process::gather)),
        users: Some(attempt("users", user::gather)),
        groups: Some(attempt("groups", group::gather)),
        software: None,
        vendor: Some(vendor),
    }
}

#[cfg(all(test, feature = "osquery"))]
mod tests {
    use super::*;

    #[test]
    fn gather_produces_serializable_facts() {
        let facts = gather();
        assert!(facts.hardware.is_some());
        assert!(facts.os.is_some());
        assert!(facts.network.is_some());
        assert!(serde_json::to_string(&facts).is_ok_and(|json| !json.is_empty()));
    }
}
