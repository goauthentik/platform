//! Windows Credential Provider (WCP) registration, for debugging sign-in at the lock screen.

use std::path::Path;

use eyre::Result;
use serde::Serialize;
use winreg::{
    RegKey,
    enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
};

use super::{Check, Status, run, tail};

/// `ak_ee_wcp_wire::CLSID_CREDENTIAL_PROVIDER`, as the installer registers it.
const CLSID: &str = "{7BCC7941-18BA-4A8E-8E0A-1D0F8E73577A}";
const PROVIDERS_KEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers";
/// Group policy "Exclude credential providers", a comma separated list of CLSIDs.
const POLICY_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows\System";
/// Written by the credential provider the first time it asks sysd, see `credprovider::sysd`.
const CAPABILITIES_KEY: &str = r"SOFTWARE\authentik Security Inc.\Platform\Capabilities";
/// The Evergreen runtime's update client, see `browser-host::webview2`.
const WEBVIEW2_KEYS: [(&str, &str); 3] = [
    (
        "HKLM",
        r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    ),
    (
        "HKLM",
        r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    ),
    (
        "HKCU",
        r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    ),
];
const NATIVE_HOSTS: [(&str, &str); 3] = [
    (
        "Chrome",
        r"SOFTWARE\Google\Chrome\NativeMessagingHosts\io.goauthentik.platform",
    ),
    (
        "Edge",
        r"SOFTWARE\Microsoft\Edge\NativeMessagingHosts\io.goauthentik.platform",
    ),
    (
        "Firefox",
        r"SOFTWARE\Mozilla\NativeMessagingHosts\io.goauthentik.platform",
    ),
];

/// Only when it's listed under `Authentication\Credential Providers`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CredentialProvider {
    /// Its `Disabled` value is set.
    disabled: bool,
    excluded_by_policy: bool,
    /// The COM server's `InprocServer32`.
    dll: Option<String>,
    /// The DLL, or `ak_browser.exe` next to it which shows the sign-in page, when they're gone.
    missing: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CachedCapabilities {
    interactive_auth_available: bool,
    debug: bool,
}

#[derive(Serialize)]
pub(crate) struct NativeHost {
    browser: &'static str,
    /// The manifest the registry points at.
    manifest: Option<String>,
    exists: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Windows {
    credential_provider: Option<CredentialProvider>,
    /// What the credential provider last cached from sysd; it doesn't ask again while set.
    cached_capabilities: Option<CachedCapabilities>,
    webview2: Option<String>,
    native_hosts: Vec<NativeHost>,
}

/// The `authentik` Event Log for the last 15 minutes, where sysd and the credential
/// provider write. `system` has no extra source on Windows.
pub(crate) async fn logs(_system: bool) -> Result<String> {
    Ok(tail(
        &run(
            "wevtutil",
            &[
                "qe",
                "authentik",
                "/f:text",
                "/q:*[System[TimeCreated[timediff(@SystemTime) <= 900000]]]",
            ],
        )
        .await?,
    ))
}

fn hklm(path: &str) -> Option<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path).ok()
}

impl Windows {
    pub(crate) fn gather(sysd_capabilities: &[String], checks: &mut Vec<Check>) -> Self {
        let me = Self {
            credential_provider: CredentialProvider::read(),
            cached_capabilities: hklm(CAPABILITIES_KEY).and_then(|k| {
                Some(CachedCapabilities {
                    interactive_auth_available: k
                        .get_value::<u32, _>("interactive_auth_available")
                        .ok()?
                        != 0,
                    debug: k.get_value::<u32, _>("debug").unwrap_or_default() != 0,
                })
            }),
            webview2: WEBVIEW2_KEYS.iter().find_map(|&(root, path)| {
                let root = if root == "HKLM" {
                    HKEY_LOCAL_MACHINE
                } else {
                    HKEY_CURRENT_USER
                };
                RegKey::predef(root)
                    .open_subkey(path)
                    .and_then(|k| k.get_value::<String, _>("pv"))
                    .ok()
                    .filter(|v| !v.is_empty() && v != "0.0.0.0")
            }),
            native_hosts: NATIVE_HOSTS
                .iter()
                .map(|&(browser, path)| {
                    let manifest = hklm(path).and_then(|k| k.get_value::<String, _>("").ok());
                    NativeHost {
                        browser,
                        exists: manifest.as_deref().is_some_and(|m| Path::new(m).exists()),
                        manifest,
                    }
                })
                .collect(),
        };
        me.checks(sysd_capabilities, checks);
        me
    }

    fn checks(&self, sysd_capabilities: &[String], checks: &mut Vec<Check>) {
        let Some(cp) = &self.credential_provider else {
            checks.push(Check::new(
                Status::Warning,
                "Credential provider isn't installed",
                "Signing in to Windows with authentik needs the Credential Provider feature of \
                 the installer.",
            ));
            return;
        };
        checks.push(if cp.missing.is_empty() {
            Check::new(
                Status::Ok,
                "Credential provider is registered",
                cp.dll.clone().unwrap_or_default(),
            )
        } else {
            Check::new(
                Status::Error,
                "Credential provider's files are missing",
                format!(
                    "CLSID {CLSID} needs {}, reinstall authentik Agent.",
                    cp.missing.join(", ")
                ),
            )
        });
        if cp.disabled {
            checks.push(Check::new(
                Status::Error,
                "Credential provider is disabled",
                format!("HKLM\\{PROVIDERS_KEY}\\{CLSID} has Disabled set."),
            ));
        }
        if cp.excluded_by_policy {
            checks.push(Check::new(
                Status::Error,
                "Group policy excludes the credential provider",
                format!("\"Exclude credential providers\" lists {CLSID}."),
            ));
        }
        checks.push(match &self.webview2 {
            Some(v) => Check::new(Status::Ok, "WebView2 runtime is installed", v),
            None => Check::new(
                Status::Error,
                "WebView2 runtime isn't installed",
                "The sign-in page at the lock screen needs the Evergreen WebView2 runtime.",
            ),
        });

        let live = sysd_capabilities.iter().any(|c| c == "AUTH_INTERACTIVE");
        match &self.cached_capabilities {
            Some(c) if !c.interactive_auth_available && live => checks.push(Check::new(
                Status::Warning,
                "Credential provider's capabilities are stale",
                format!(
                    "It cached that sysd can't do interactive sign-in, but sysd now can. Delete \
                     HKLM\\{CAPABILITIES_KEY} so it asks again."
                ),
            )),
            Some(c) if !c.interactive_auth_available => checks.push(Check::new(
                Status::Error,
                "Interactive sign-in isn't available",
                "sysd doesn't offer it, so the credential provider shows no authentik tile.",
            )),
            _ => {}
        }
    }
}

impl CredentialProvider {
    fn read() -> Option<Self> {
        let provider = hklm(&format!(r"{PROVIDERS_KEY}\{CLSID}"))?;
        let dll = RegKey::predef(HKEY_CLASSES_ROOT)
            .open_subkey(format!(r"CLSID\{CLSID}\InprocServer32"))
            .and_then(|k| k.get_value::<String, _>(""))
            .ok();
        let mut missing = Vec::new();
        match &dll {
            None => missing.push(format!(r"HKCR\CLSID\{CLSID}\InprocServer32")),
            Some(dll) => {
                let dll = Path::new(dll);
                let browser = dll.with_file_name("ak_browser.exe");
                for file in [dll, browser.as_path()] {
                    if !file.exists() {
                        missing.push(file.display().to_string());
                    }
                }
            }
        }
        let excluded = hklm(POLICY_KEY)
            .and_then(|k| k.get_value::<String, _>("ExcludedCredentialProviders").ok())
            .is_some_and(|list| excludes(&list, CLSID));
        Some(Self {
            disabled: provider.get_value::<u32, _>("Disabled").unwrap_or_default() != 0,
            excluded_by_policy: excluded,
            dll,
            missing,
        })
    }
}

fn excludes(list: &str, clsid: &str) -> bool {
    list.split([',', ';'])
        .any(|c| c.trim().eq_ignore_ascii_case(clsid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_excluded_clsids() {
        assert!(excludes(
            "{60b78e88-ead8-445c-9cfd-0b87f74ea6cd}, {7bcc7941-18ba-4a8e-8e0a-1d0f8e73577a}",
            CLSID
        ));
        assert!(!excludes("{60b78e88-ead8-445c-9cfd-0b87f74ea6cd}", CLSID));
    }
}
