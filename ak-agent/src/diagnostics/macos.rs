//! Platform SSO and Extensible SSO state as macOS reports it, for debugging the PSSO extension.

use std::collections::BTreeMap;

use eyre::Result;
use serde::Serialize;
use serde_json::{Map, Value};
use url::Url;

use super::{Check, Status, run, tail};

const EXTENSION_IDS: [&str; 2] = [
    "io.goauthentik.platform.psso",
    "io.goauthentik.dev.platform.psso",
];
/// They hold the device token and credentials, which must not end up in a copied report.
const SECRET_KEYS: [&str; 2] = ["customNonceRequestValues", "temporaryAccountCredentials"];
/// Profile payloads MDM installed, as the preferences macOS made of them. World readable.
const MANAGED_PREFS: &str = "/Library/Managed Preferences";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Extension {
    identifier: String,
    version: String,
    path: String,
    /// pluginkit's user election: false when the user turned it off.
    enabled: Option<bool>,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SsoTokens {
    received: Option<String>,
    expiration: Option<String>,
    expired: bool,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlatformSso {
    device: Option<Map<String, Value>>,
    login: Option<Map<String, Value>>,
    user: Option<Map<String, Value>>,
    tokens: Option<SsoTokens>,
}

/// The `com.apple.extensiblesso` payload: which URLs macOS hands to the extension, which is
/// what lets browsers and apps sign in with the device's session.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Esso {
    extension_identifier: String,
    team_identifier: String,
    #[serde(rename = "type")]
    kind: String,
    urls: Vec<String>,
    /// `authsrv:` entries of the associated domains payload; macOS only hands a URL to the
    /// extension when its host is also listed here.
    associated_domains: Vec<String>,
    /// authentik URL from the `io.goauthentik.platform` payload, without its registration token.
    managed_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MacOs {
    /// `profiles status -type enrollment`, e.g. "MDM enrollment" -> "Yes (User Approved)".
    mdm: BTreeMap<String, String>,
    /// Every PSSO extension macOS knows about, not only ours.
    extensions: Vec<Extension>,
    platform_sso: PlatformSso,
    esso: Option<Esso>,
    errors: Vec<String>,
}

/// Recent log lines from authentik's processes and the PSSO extension, plus Apple's SSO
/// framework with `system`.
pub async fn logs(system: bool) -> Result<String> {
    let mut predicate =
        r#"process BEGINSWITH "ak-" OR subsystem BEGINSWITH "io.goauthentik""#.to_owned();
    if system {
        predicate.push_str(r#" OR subsystem == "com.apple.AppSSO""#);
    }
    let out = run(
        "/usr/bin/log",
        &[
            "show",
            "--last",
            "15m",
            "--style",
            "compact",
            "--predicate",
            &predicate,
        ],
    )
    .await?;
    Ok(tail(&out))
}

impl MacOs {
    pub(crate) async fn gather(active_domain: Option<&str>, checks: &mut Vec<Check>) -> Self {
        let mut errors = Vec::new();
        let mdm = match run("/usr/bin/profiles", &["status", "-type", "enrollment"]).await {
            Ok(out) => out
                .lines()
                .filter_map(|l| l.split_once(": "))
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                .collect(),
            Err(e) => {
                errors.push(format!("{e:#}"));
                BTreeMap::new()
            }
        };
        let extensions = match run(
            "/usr/bin/pluginkit",
            &["-m", "-v", "-p", "com.apple.AppSSO.idp-extension"],
        )
        .await
        {
            Ok(out) => out.lines().filter_map(Extension::parse).collect(),
            Err(e) => {
                errors.push(format!("{e:#}"));
                Vec::new()
            }
        };
        let platform_sso = match run("/usr/bin/app-sso", &["platform", "-s"]).await {
            Ok(out) => PlatformSso::parse(&out),
            Err(e) => {
                errors.push(format!("{e:#}"));
                PlatformSso::default()
            }
        };
        let esso = Esso::read().await;
        let me = Self {
            mdm,
            extensions,
            platform_sso,
            esso,
            errors,
        };
        me.checks(active_domain, checks);
        me.esso_checks(active_domain, checks);
        me
    }

    fn esso_checks(&self, active_domain: Option<&str>, checks: &mut Vec<Check>) {
        let Some(esso) = &self.esso else {
            // Without a Platform SSO configuration that's already reported.
            if self.platform_sso.device.is_some() {
                checks.push(Check::new(
                    Status::Warning,
                    "Extensible SSO profile not found",
                    format!("{MANAGED_PREFS}/com.apple.extensiblesso.plist doesn't exist."),
                ));
            }
            return;
        };
        if esso.kind != "Redirect" {
            checks.push(Check::new(
                Status::Error,
                "Extensible SSO isn't a Redirect extension",
                format!("The profile sets Type \"{}\".", esso.kind),
            ));
        }
        let Some(domain) = active_domain else { return };
        if let Some(url) = &esso.managed_url
            && !same_origin(url, domain)
        {
            checks.push(Check::new(
                Status::Warning,
                "MDM configured another authentik",
                format!("The io.goauthentik.platform profile sets {url}, sysd uses {domain}."),
            ));
        }
        if !esso.urls.iter().any(|u| same_origin(u, domain)) {
            checks.push(Check::new(
                Status::Error,
                "Extensible SSO doesn't cover the active domain",
                format!(
                    "The profile's URLs are {}, add {domain}. Browsers and apps won't get the \
                     device's session for it.",
                    esso.urls.join(", ")
                ),
            ));
            return;
        }
        let host = Url::parse(domain)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        if esso
            .associated_domains
            .iter()
            .any(|d| authsrv_host(d) == host)
        {
            checks.push(Check::new(
                Status::Ok,
                "Extensible SSO covers the active domain",
                format!("authsrv:{host}"),
            ));
        } else {
            checks.push(Check::new(
                Status::Error,
                "Associated domain is missing",
                format!(
                    "macOS only hands {domain} to the extension with \"authsrv:{host}\" in the \
                     associated domains profile, it has {}.",
                    if esso.associated_domains.is_empty() {
                        "none".to_owned()
                    } else {
                        esso.associated_domains.join(", ")
                    }
                ),
            ));
        }
    }

    fn checks(&self, active_domain: Option<&str>, checks: &mut Vec<Check>) {
        let ours: Vec<_> = self
            .extensions
            .iter()
            .filter(|e| EXTENSION_IDS.contains(&e.identifier.as_str()))
            .collect();
        checks.push(match ours.as_slice() {
            [] => Check::new(
                Status::Error,
                "PSSO extension isn't registered",
                "macOS doesn't know authentik's Platform SSO extension. Install authentik Agent \
                 into /Applications and open it once.",
            ),
            [e] if e.enabled == Some(false) => Check::new(
                Status::Error,
                "PSSO extension is turned off",
                format!("{} is registered but disabled.", e.path),
            ),
            [e] if !cfg!(debug_assertions) && e.version != ak_meta::version() => Check::new(
                Status::Warning,
                "PSSO extension is a different version",
                format!(
                    "The registered extension is {}, this app is {}: {}",
                    e.version,
                    ak_meta::version(),
                    e.path
                ),
            ),
            [e] => Check::new(
                Status::Ok,
                "PSSO extension is registered",
                format!("{} ({})", e.path, e.version),
            ),
            many => Check::new(
                Status::Warning,
                "Several PSSO extensions are registered",
                format!(
                    "macOS may pick any of them: {}",
                    many.iter()
                        .map(|e| format!("{} ({})", e.path, e.version))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ),
        });

        let enrolled = self
            .mdm
            .get("MDM enrollment")
            .is_some_and(|v| v.starts_with("Yes"));
        checks.push(if enrolled {
            Check::new(
                Status::Ok,
                "Enrolled in MDM",
                self.mdm.get("MDM server").cloned().unwrap_or_default(),
            )
        } else {
            Check::new(
                Status::Error,
                "Not enrolled in MDM",
                "Platform SSO is configured by a profile only MDM can install.",
            )
        });

        let Some(device) = &self.platform_sso.device else {
            checks.push(Check::new(
                Status::Error,
                "Platform SSO isn't configured",
                "No Platform SSO configuration profile is installed for this device.",
            ));
            return;
        };
        let extension = str_value(device, "extensionIdentifier");
        if !EXTENSION_IDS.contains(&extension) {
            checks.push(Check::new(
                Status::Error,
                "Platform SSO uses another extension",
                format!("The installed profile configures \"{extension}\"."),
            ));
            return;
        }
        checks.push(
            if device.get("registrationCompleted") == Some(&Value::Bool(true)) {
                Check::new(
                    Status::Ok,
                    "Device is registered",
                    str_value(device, "loginType"),
                )
            } else {
                Check::new(
                    Status::Error,
                    "Device registration isn't complete",
                    "Finish it from the \"Registration required\" notification, or in System \
                     Settings > Users & Groups > Network Account Server.",
                )
            },
        );

        match &self.platform_sso.user {
            None => checks.push(Check::new(
                Status::Warning,
                "This user isn't registered",
                "Register from the notification or in System Settings > Users & Groups.",
            )),
            Some(user) => {
                let state = str_value(user, "state");
                checks.push(if state.starts_with("POUserStateNormal") {
                    Check::new(Status::Ok, "User is registered", state)
                } else {
                    Check::new(Status::Warning, "User needs attention", state)
                });
            }
        }

        if let Some(login) = &self.platform_sso.login {
            let endpoint = str_value(login, "tokenEndpointURL");
            match active_domain {
                Some(domain) if !same_origin(endpoint, domain) => checks.push(Check::new(
                    Status::Error,
                    "Platform SSO points at another authentik",
                    format!(
                        "Its token endpoint is {endpoint}, but sysd's active domain is {domain}. \
                         Sign-in and the browser session handover fail until they match: \
                         re-register, or join the right domain."
                    ),
                )),
                Some(_) => checks.push(Check::new(
                    Status::Ok,
                    "Platform SSO matches the active domain",
                    endpoint,
                )),
                None => {}
            }
        }

        if let Some(tokens) = &self.platform_sso.tokens
            && tokens.expired
        {
            checks.push(Check::new(
                Status::Warning,
                "Platform SSO tokens expired",
                format!(
                    "They expired {}. macOS renews them at the next login or unlock.",
                    tokens.expiration.as_deref().unwrap_or("at an unknown time")
                ),
            ));
        }
    }
}

impl Esso {
    /// `None` when no extensible SSO payload for our extension is installed.
    async fn read() -> Option<Self> {
        let esso = managed_pref("com.apple.extensiblesso").await?;
        // One payload is a dictionary; several end up in an array.
        let esso = match esso {
            Value::Array(all) => all.into_iter().find(|p| {
                EXTENSION_IDS.contains(
                    &p.get("ExtensionIdentifier")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )
            })?,
            one => one,
        };
        let text = |key: &str| {
            esso.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let associated_domains = managed_pref("com.apple.associated-domains")
            .await
            .map_or_else(Vec::new, |v| parse_associated_domains(&v));
        Some(Self {
            extension_identifier: text("ExtensionIdentifier"),
            team_identifier: text("TeamIdentifier"),
            kind: text("Type"),
            urls: string_list(esso.get("URLs")),
            associated_domains,
            managed_url: managed_pref("io.goauthentik.platform")
                .await
                .and_then(|v| v.get("URL").and_then(Value::as_str).map(str::to_owned)),
        })
    }
}

/// A managed preferences domain as JSON, `None` when MDM installed none.
async fn managed_pref(domain: &str) -> Option<Value> {
    let path = format!("{MANAGED_PREFS}/{domain}.plist");
    let json = run("/usr/bin/plutil", &["-convert", "json", "-o", "-", &path])
        .await
        .ok()?;
    serde_json::from_str(&json).ok()
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map_or_else(Vec::new, |a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// Every `authsrv:` entry, from each app's configuration.
fn parse_associated_domains(v: &Value) -> Vec<String> {
    v.get("Configuration")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|c| string_list(c.get("AssociatedDomains")))
        .filter(|d| d.starts_with("authsrv:"))
        .collect()
}

/// `authsrv:host?mode=developer` -> `host`.
fn authsrv_host(entry: &str) -> &str {
    let host = entry.trim_start_matches("authsrv:");
    host.split_once('?').map_or(host, |(h, _)| h)
}

impl Extension {
    /// Parses a `pluginkit -m -v` line: `+    id(version)\tuuid\tdate\tpath`.
    fn parse(line: &str) -> Option<Self> {
        let line = line.trim_start();
        let (enabled, line) = if let Some(rest) = line.strip_prefix('+') {
            (Some(true), rest)
        } else if let Some(rest) = line.strip_prefix('-') {
            (Some(false), rest)
        } else {
            (None, line)
        };
        let mut fields = line.split('\t');
        let (identifier, version) = fields.next()?.trim().split_once('(')?;
        Some(Self {
            identifier: identifier.to_owned(),
            version: version.trim_end_matches(')').to_owned(),
            path: fields.next_back()?.trim().to_owned(),
            enabled,
        })
    }
}

impl PlatformSso {
    /// Parses `app-sso platform -s`: titled sections, each a JSON object, then the SSO tokens.
    fn parse(out: &str) -> Self {
        let mut sections: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let mut current = None;
        for line in out.lines() {
            if !line.starts_with(' ') && line.ends_with(':') && !line.starts_with('}') {
                current = Some(line.trim_end_matches(':'));
                continue;
            }
            if let Some(c) = current {
                sections.entry(c).or_default().push(line);
            }
        }
        let json = |name: &str| {
            let mut map: Map<String, Value> =
                serde_json::from_str(&sections.get(name)?.join("\n")).ok()?;
            map.retain(|k, _| !k.starts_with('_'));
            for k in SECRET_KEYS {
                if let Some(v) = map.get_mut(k) {
                    *v = Value::String("<redacted>".to_owned());
                }
            }
            Some(map)
        };
        Self {
            device: json("Device Configuration"),
            login: json("Login Configuration"),
            user: json("User Configuration"),
            tokens: SsoTokens::parse(&out.lines().collect::<Vec<_>>()),
        }
    }
}

impl SsoTokens {
    /// The values follow "Received:" and "Expiration:" on their own lines.
    fn parse(lines: &[&str]) -> Option<Self> {
        let start = lines.iter().position(|l| *l == "SSO Tokens:")?;
        let mut tokens = Self::default();
        for pair in lines.get(start..)?.windows(2) {
            let [key, value] = pair else { continue };
            let value = value.trim().to_owned();
            match *key {
                "Received:" => tokens.received = Some(value),
                "Expiration:" => {
                    tokens.expired = value.contains("(Expired)");
                    tokens.expiration = Some(value.replace("(Expired)", "").trim().to_owned());
                }
                _ => {}
            }
        }
        Some(tokens)
    }
}

fn same_origin(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Ok(a), Ok(b)) => {
            a.scheme() == b.scheme()
                && a.host_str() == b.host_str()
                && a.port_or_known_default() == b.port_or_known_default()
        }
        _ => false,
    }
}

fn str_value<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = r#"Time: 2026-12-18 03:28:14 +0000

Device Configuration:
 {
  "_deviceSigningKeyData" : "secret",
  "extensionIdentifier" : "io.goauthentik.platform.psso",
  "registrationCompleted" : true
}

Login Configuration:
 {
  "customNonceRequestValues" : {
    "x-ak-device-token" : "secret"
  },
  "tokenEndpointURL" : "https://auth.example.com/endpoint/apple/sso/token/"
}

User Configuration:
 {
  "_sepKeyData" : "secret",
  "state" : "POUserStateNeedsAuthentication (1)",
  "userLoginConfiguration" : {
    "loginUserName" : "jane"
  }
}

SSO Tokens:
Received:
2026-10-06T10:12:57Z
Expiration:
2026-10-06T10:42:57Z (Expired)
"#;

    #[test]
    fn parses_status_without_secrets() {
        let sso = PlatformSso::parse(STATUS);
        let device = sso.device.expect("device section");
        assert_eq!(
            str_value(&device, "extensionIdentifier"),
            "io.goauthentik.platform.psso"
        );
        assert!(!device.contains_key("_deviceSigningKeyData"));
        let login = sso.login.expect("login section");
        assert_eq!(login["customNonceRequestValues"], "<redacted>");
        let user = sso.user.expect("user section");
        assert!(!user.contains_key("_sepKeyData"));
        let tokens = sso.tokens.expect("tokens");
        assert!(tokens.expired);
        assert_eq!(tokens.expiration.as_deref(), Some("2026-10-06T10:42:57Z"));
        assert!(
            !serde_json::to_string(&PlatformSso::parse(STATUS))
                .expect("serializes")
                .contains("secret")
        );
    }

    #[test]
    fn parses_associated_domains() {
        let v = serde_json::json!({"Configuration": [{
            "AssociatedDomains": ["authsrv:id.example.com", "authsrv:dev.example.com?mode=developer", "webcredentials:x"],
        }]});
        let domains = parse_associated_domains(&v);
        assert_eq!(domains.len(), 2);
        assert_eq!(authsrv_host(&domains[1]), "dev.example.com");
    }

    #[test]
    fn compares_origins() {
        assert!(same_origin(
            "https://auth.example.com/endpoint/apple/sso/token/",
            "https://auth.example.com"
        ));
        assert!(!same_origin(
            "https://auth.example.com/token/",
            "https://other.example.com"
        ));
    }

    #[test]
    fn parses_pluginkit_lines() {
        let e = Extension::parse(
            "+    io.goauthentik.platform.psso(0.80.0)\tA31A\t2026-12-17 14:55:31 \
             +0000\t/Applications/authentik Agent.app/Contents/PlugIns/PSSO.appex",
        )
        .expect("parses");
        assert_eq!(e.identifier, "io.goauthentik.platform.psso");
        assert_eq!(e.version, "0.80.0");
        assert_eq!(e.enabled, Some(true));
        assert!(e.path.ends_with("PSSO.appex"));
        assert!(Extension::parse(" (4 plug-ins)").is_none());
    }
}
