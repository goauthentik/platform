//! Facts for phones, where osquery doesn't run: what the app knows, plus sysinfo.

use std::collections::HashMap;

use authentik_client::models::{
    DeviceFactsOsFamily, DeviceFactsRequest, HardwareRequest, NetworkRequest,
    OperatingSystemRequest,
};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

/// What only the app can tell; phones hide these from native code.
pub struct MobileInfo {
    pub family: DeviceFactsOsFamily,
    /// "iOS", "Android".
    pub os_name: String,
    pub os_version: String,
    pub manufacturer: Option<String>,
    pub model: String,
    /// Stable per-install ID (identifierForVendor, ANDROID_ID): phones don't expose the serial.
    pub serial: String,
    /// The user-assigned device name.
    pub hostname: String,
    pub app_version: String,
    /// Whether a passcode or screen lock is set.
    pub screen_lock: bool,
}

/// authentik rejects blank strings; leave those fields out instead.
fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub fn gather(info: MobileInfo) -> DeviceFactsRequest {
    let sys = System::new_with_specifics(
        RefreshKind::nothing()
            .with_memory(MemoryRefreshKind::nothing().with_ram())
            .with_cpu(CpuRefreshKind::nothing()),
    )
    .ok();
    let cpus = sys.as_ref().map(System::cpus).unwrap_or_default();
    let vendor = serde_json::json!({
        "agent_version": info.app_version,
        "screen_lock": info.screen_lock,
    });
    DeviceFactsRequest {
        hardware: Some(Some(HardwareRequest {
            manufacturer: info.manufacturer,
            model: non_empty(info.model),
            serial: info.serial,
            cpu_name: cpus.first().map(|c| c.brand().to_owned()),
            cpu_count: i32::try_from(cpus.len()).ok().filter(|n| *n > 0),
            memory_bytes: sys
                .as_ref()
                .and_then(|s| i64::try_from(s.total_memory()).ok())
                .filter(|n| *n > 0),
        })),
        os: Some(Some(OperatingSystemRequest {
            family: info.family,
            name: non_empty(info.os_name),
            version: non_empty(info.os_version),
            arch: Some(crate::go_style_arch()),
        })),
        // ponytail: no interfaces; phones randomise MACs and change IPs constantly.
        network: Some(Some(NetworkRequest {
            hostname: info.hostname,
            interfaces: Vec::new(),
            ..Default::default()
        })),
        vendor: Some(HashMap::from([(
            "goauthentik.io/platform".to_owned(),
            vendor,
        )])),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_fills_app_info() {
        let facts = gather(MobileInfo {
            family: DeviceFactsOsFamily::IOs,
            os_name: "iOS".to_owned(),
            os_version: "27.0".to_owned(),
            manufacturer: Some("Apple".to_owned()),
            model: "iPhone".to_owned(),
            serial: "abc".to_owned(),
            hostname: "Jens's iPhone".to_owned(),
            app_version: "0.74.0".to_owned(),
            screen_lock: true,
        });
        let json = serde_json::to_value(&facts).unwrap_or_default();
        assert_eq!(json["hardware"]["serial"], "abc");
        assert_eq!(json["os"]["family"], "i_os");
        assert_eq!(json["network"]["hostname"], "Jens's iPhone");
        assert_eq!(
            json["vendor"]["goauthentik.io/platform"]["screen_lock"],
            true
        );
        assert_eq!(
            json["hardware"]["cpu_count"].as_i64().map(|n| n > 0),
            Some(true)
        );
    }

    #[test]
    fn gather_omits_blank_strings() {
        let facts = gather(MobileInfo {
            family: DeviceFactsOsFamily::Android,
            os_name: String::new(),
            os_version: String::new(),
            manufacturer: None,
            model: String::new(),
            serial: "abc".to_owned(),
            hostname: "Pixel".to_owned(),
            app_version: "0.74.0".to_owned(),
            screen_lock: false,
        });
        let json = serde_json::to_value(&facts).unwrap_or_default();
        assert!(json["os"].get("version").is_none());
        assert!(json["hardware"].get("model").is_none());
    }
}
