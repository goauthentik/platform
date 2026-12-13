use std::sync::{LazyLock, RwLock};

use authentik_client::models::HardwareRequest;
use eyre::Result;
use serde::Deserialize;

use crate::query::{non_empty, query_named};

/// Lets an embedding host supply the serial directly, bypassing the
/// osquery-based lookup. Checked unconditionally on every platform, though
/// today only macOS embedding contexts actually set it.
static STATIC_SERIAL: LazyLock<RwLock<Option<String>>> = LazyLock::new(|| RwLock::new(None));

/// Pass `None` to clear the override.
pub fn set_static_serial(serial: Option<String>) {
    if let Ok(mut guard) = STATIC_SERIAL.write() {
        *guard = serial;
    }
}

pub(crate) fn static_serial() -> Option<String> {
    let guard = STATIC_SERIAL.read().ok()?;
    guard.clone()
}

#[derive(Deserialize)]
struct SystemInfoRow {
    #[serde(default)]
    hardware_vendor: String,
    #[serde(default)]
    hardware_model: String,
    #[serde(default)]
    hardware_serial: String,
    #[serde(default)]
    cpu_brand: String,
    #[serde(default)]
    cpu_logical_cores: String,
    #[serde(default)]
    physical_memory: String,
}

/// From osquery, falling back to sysinfo (and the platform on mobile) when osquery is
/// unavailable or not compiled in.
fn system_info_row() -> Result<SystemInfoRow> {
    match query_named::<SystemInfoRow>("system_info")
        .ok()
        .and_then(|rows| rows.into_iter().next())
    {
        Some(row) => Ok(row),
        None => native_row(),
    }
}

fn native_row() -> Result<SystemInfoRow> {
    let mut sys = sysinfo::System::new()?;
    sys.refresh_cpu_list(sysinfo::CpuRefreshKind::nothing());
    sys.refresh_memory();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let (vendor, model) = (crate::mobile::manufacturer(), crate::mobile::model());
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let (vendor, model) = (None, sysinfo::Product::name().ok());
    Ok(SystemInfoRow {
        hardware_vendor: vendor.unwrap_or_default(),
        hardware_model: model.unwrap_or_default(),
        hardware_serial: sysinfo::Product::serial_number().unwrap_or_default(),
        cpu_brand: sys.cpus().first().map_or_default(|c| c.brand().to_owned()),
        cpu_logical_cores: sys.cpus().len().to_string(),
        physical_memory: sys.total_memory().to_string(),
    })
}

fn native_serial(row: &SystemInfoRow) -> Result<String> {
    let serial = non_empty(row.hardware_serial.clone())
        .ok_or_else(|| eyre::eyre!("hardware_serial missing or empty in system_info"));

    // On linux, if we don't have a hardware serial, fallback to machine-id
    #[cfg(target_os = "linux")]
    {
        if serial.is_err() {
            use std::fs;

            let contents = fs::read_to_string("/etc/machine-id")?;
            return Ok(contents.trim().to_owned());
        }
    }

    // On windows, fall back to the cryptography MachineGuid, which is generated
    // at install time and stable for the lifetime of that OS install.
    #[cfg(target_os = "windows")]
    {
        if serial.is_err() {
            return machine_guid();
        }
    }
    serial
}

#[cfg(target_os = "windows")]
fn machine_guid() -> Result<String> {
    use winreg::{
        RegKey,
        enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY},
    };

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    // KEY_WOW64_64KEY so a 32-bit build isn't redirected into Wow6432Node,
    // where MachineGuid doesn't exist.
    let key = hklm.open_subkey_with_flags(
        r"SOFTWARE\Microsoft\Cryptography",
        KEY_READ | KEY_WOW64_64KEY,
    )?;
    let guid: String = key.get_value("MachineGuid")?;
    non_empty(guid.trim().to_owned()).ok_or_else(|| eyre::eyre!("MachineGuid missing or empty"))
}

/// Mobile platforms expose no hardware serial to apps, so there the host must provide one with
/// [`set_static_serial`] (e.g. `identifierForVendor` on iOS), or this fails.
pub fn gather() -> Result<HardwareRequest> {
    let row = system_info_row()?;
    let serial = match static_serial() {
        Some(serial) => serial,
        None => native_serial(&row)?,
    };

    Ok(HardwareRequest {
        manufacturer: non_empty(row.hardware_vendor),
        model: non_empty(row.hardware_model),
        serial,
        cpu_name: non_empty(row.cpu_brand),
        cpu_count: row.cpu_logical_cores.parse::<i32>().ok(),
        memory_bytes: row.physical_memory.parse::<i64>().ok(),
    })
}

/// Also used for enrollment and JWT `iss` claims, where a full [`gather`]
/// would be wasteful.
pub fn serial() -> Result<String> {
    if let Some(serial) = static_serial() {
        return Ok(serial);
    }
    native_serial(&system_info_row()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_produces_positive_memory_and_cpu_count() {
        // Virtualized CI runners commonly report no hardware_serial via
        // osquery's system_info table; use the static-serial override so
        // this test doesn't depend on the host exposing a real one.
        set_static_serial(Some("test-serial".to_string()));
        let hw = gather().unwrap();
        set_static_serial(None);
        assert!(hw.memory_bytes.is_some_and(|b| b > 0));
        assert!(hw.cpu_count.is_some_and(|c| c > 0));
        assert!(!hw.serial.is_empty());
    }

    /// Every Windows install has this key, so the serial fallback is always
    /// available there.
    #[cfg(target_os = "windows")]
    #[test]
    fn machine_guid_is_readable() {
        assert!(!machine_guid().unwrap_or_default().is_empty());
    }
}
