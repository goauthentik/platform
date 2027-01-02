//! The diagnostics page as cards of lists and tables, built from the serialized [`Report`].
#![expect(
    clippy::indexing_slicing,
    reason = "indexing a serde_json::Value by key yields Null instead of panicking"
)]

use serde_json::Value;

use crate::{
    diagnostics::Report,
    ui::{Badge, Tone},
};

/// A run of text in a cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Code(String),
    Muted(String),
    Error(String),
    Badge(Badge),
}

pub type Cell = Vec<Span>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Intro(String),
    Error(String),
    Heading(String),
    /// Label and value pairs.
    List(Vec<(String, Cell)>),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<Cell>>,
    },
    /// Collapsed text to copy.
    Code {
        summary: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    /// Spans the whole row of the grid.
    pub wide: bool,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub badge: Badge,
    pub title: String,
    pub detail: String,
    /// A fix the page offers; only `reregister` exists, on macOS.
    pub action: Option<String>,
}

/// Where the logs come from, and the switch adding the OS's related ones, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogSource {
    pub intro: &'static str,
    pub system: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The report as copied to the clipboard.
    pub json: Value,
    pub checks: Vec<Check>,
    pub cards: Vec<Card>,
    pub logs: LogSource,
}

fn text(s: impl Into<String>) -> Cell {
    vec![Span::Text(s.into())]
}

fn code(s: impl Into<String>) -> Cell {
    vec![Span::Code(s.into())]
}

fn muted(s: impl Into<String>) -> Cell {
    vec![Span::Muted(s.into())]
}

fn badge(label: &str, tone: Tone) -> Cell {
    vec![Span::Badge(Badge::new(label, tone))]
}

fn str_of(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// A text cell, `-` when unset.
fn opt(v: &Value) -> Cell {
    str_of(v).map_or_else(|| muted("-"), text)
}

fn yes_no(v: &Value) -> Cell {
    match v.as_bool() {
        Some(true) => text("Yes"),
        Some(false) => text("No"),
        None => muted("-"),
    }
}

fn exists(ok: bool) -> Cell {
    if ok {
        badge("Exists", Tone::Success)
    } else {
        badge("Missing", Tone::Danger)
    }
}

fn joined(v: &Value) -> String {
    v.as_array()
        .map_or_default(|a| a.iter().filter_map(str_of).collect::<Vec<_>>().join(", "))
}

fn list(items: Vec<(&str, Cell)>) -> Block {
    Block::List(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn card(title: &str, wide: bool, blocks: Vec<Block>) -> Card {
    Card {
        title: title.to_owned(),
        wide,
        blocks,
    }
}

fn errors(v: &Value) -> Vec<Block> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(str_of)
        .map(Block::Error)
        .collect()
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

impl Page {
    pub fn new(report: &Report) -> Self {
        let r = serde_json::to_value(report).unwrap_or_default();
        let checks = array(&r["checks"])
            .iter()
            .map(|c| Check {
                badge: match c["status"].as_str() {
                    Some("ok") => Badge::new("OK", Tone::Success),
                    Some("warning") => Badge::new("Warning", Tone::Warning),
                    _ => Badge::new("Error", Tone::Danger),
                },
                title: str_of(&c["title"]).unwrap_or_default(),
                detail: str_of(&c["detail"]).unwrap_or_default(),
                action: str_of(&c["action"]),
            })
            .collect();

        let mut cards = vec![
            card(
                "This app",
                false,
                vec![list(vec![
                    ("Version", opt(&r["app"]["version"])),
                    (
                        "Build",
                        text(if r["app"]["debugBuild"].as_bool() == Some(true) {
                            "Debug"
                        } else {
                            "Release"
                        }),
                    ),
                    ("OS", opt(&r["app"]["os"])),
                    ("Executable", opt(&r["app"]["executable"])),
                ])],
            ),
            card(
                "sysd",
                false,
                vec![list(vec![
                    ("Version", opt(&r["sysd"]["version"])),
                    ("Server version", opt(&r["sysd"]["serverVersion"])),
                    ("Capabilities", text(joined(&r["sysd"]["capabilities"]))),
                    (
                        "Error",
                        str_of(&r["sysd"]["error"])
                            .map_or_else(|| muted("-"), |e| vec![Span::Error(e)]),
                    ),
                ])],
            ),
            card("Domains", true, vec![Self::domains(&r)]),
            card("DPoP keys", true, vec![Self::dpop(&r)]),
        ];
        cards.extend(Self::macos(&r));
        cards.extend(Self::linux(&r));
        cards.extend(Self::windows(&r));
        cards.push(card(
            "Files and sockets",
            true,
            vec![Block::Table {
                headers: Vec::new(),
                rows: array(&r["paths"])
                    .iter()
                    .map(|p| {
                        let ok = p["exists"].as_bool() == Some(true);
                        vec![
                            opt(&p["label"]),
                            code(str_of(&p["path"]).unwrap_or_default()),
                            if ok {
                                badge("Exists", Tone::Success)
                            } else {
                                badge("Missing", Tone::Muted)
                            },
                        ]
                    })
                    .collect(),
            }],
        ));

        let logs = if r.get("macos").is_some() {
            LogSource {
                intro: "The last 15 minutes from authentik Agent, sysd and the PSSO extension.",
                system: Some("Include Apple's SSO framework"),
            }
        } else if r.get("linux").is_some() {
            LogSource {
                intro: "The last 15 minutes of sysd's and authentik Agent's journal. Users \
                        outside the systemd-journal and adm groups only see their own processes.",
                system: Some("Include PAM and sshd (authpriv)"),
            }
        } else {
            LogSource {
                intro: "The last 15 minutes of the authentik event log, from sysd and the \
                        credential provider.",
                system: None,
            }
        };

        Self {
            json: r,
            checks,
            cards,
            logs,
        }
    }

    /// The summary badge next to the checks' title.
    pub fn checks_badge(&self) -> Badge {
        match self
            .checks
            .iter()
            .filter(|c| c.badge.tone != Tone::Success)
            .count()
        {
            0 => Badge::new("All passed", Tone::Success),
            n => Badge::new(format!("{n} need attention"), Tone::Warning),
        }
    }

    /// The report to share, stamped with when it was copied.
    pub fn export(&self) -> String {
        let mut report = serde_json::Map::new();
        report.insert(
            "generated".into(),
            chrono::Utc::now()
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                .into(),
        );
        if let Some(o) = self.json.as_object() {
            report.extend(o.clone());
        }
        serde_json::to_string_pretty(&report).unwrap_or_default()
    }

    fn domains(r: &Value) -> Block {
        if let Some(e) = str_of(&r["domainsError"]) {
            return Block::Error(e);
        }
        let domains = array(&r["domains"]);
        if domains.is_empty() {
            return Block::Intro("Not joined to a domain.".into());
        }
        Block::Table {
            headers: ["Name", "URL", "State", "Clock skew"]
                .map(str::to_owned)
                .to_vec(),
            rows: domains
                .iter()
                .map(|d| {
                    let state = format!(
                        "{}, {}{}",
                        if d["active"].as_bool() == Some(true) {
                            "Active"
                        } else {
                            "Inactive"
                        },
                        if d["healthy"].as_bool() == Some(true) {
                            "healthy"
                        } else {
                            "unhealthy"
                        },
                        if d["managed"].as_bool() == Some(true) {
                            ", managed"
                        } else {
                            ""
                        },
                    );
                    let skew = match str_of(&d["reachError"]) {
                        Some(e) => vec![Span::Error(e)],
                        None => text(format!(
                            "{}s",
                            str_of(&d["clockSkewSecs"]).unwrap_or_else(|| "?".into())
                        )),
                    };
                    vec![opt(&d["name"]), opt(&d["url"]), text(state), skew]
                })
                .collect(),
        }
    }

    fn dpop(r: &Value) -> Block {
        let keys = array(&r["dpop"]);
        if keys.is_empty() {
            return Block::Intro("No profiles.".into());
        }
        Block::Table {
            headers: ["Profile", "Key", "Storage", "Thumbprint"]
                .map(str::to_owned)
                .to_vec(),
            rows: keys
                .iter()
                .map(|k| {
                    let backend = match k["backend"].as_str() {
                        Some("hardware") => text("Hardware"),
                        Some("software") => text("Software"),
                        _ => muted("Not bound"),
                    };
                    let storage = if let Some(e) = str_of(&k["error"]) {
                        vec![Span::Error(e)]
                    } else if let Some(s) = str_of(&k["storage"]) {
                        let hw = k["hardwareProtected"].as_bool() == Some(true);
                        vec![
                            Span::Text(s),
                            Span::Badge(if hw {
                                Badge::new("Hardware-protected", Tone::Success)
                            } else {
                                Badge::new("Not hardware-protected", Tone::Warning)
                            }),
                        ]
                    } else {
                        muted("-")
                    };
                    let thumbprint = str_of(&k["thumbprint"]).map_or_else(|| muted("-"), code);
                    vec![opt(&k["profile"]), backend, storage, thumbprint]
                })
                .collect(),
        }
    }

    fn macos(r: &Value) -> Vec<Card> {
        let Some(mac) = r.get("macos") else {
            return Vec::new();
        };
        let pso = &mac["platformSso"];
        let (device, login, user, tokens) =
            (&pso["device"], &pso["login"], &pso["user"], &pso["tokens"]);
        let mut expires = opt(&tokens["expiration"]);
        if tokens["expired"].as_bool() == Some(true) && str_of(&tokens["expiration"]).is_some() {
            expires.push(Span::Badge(Badge::new("Expired", Tone::Warning)));
        }
        let mut blocks = errors(&mac["errors"]);
        blocks.push(list(vec![
            ("MDM enrollment", opt(&mac["mdm"]["MDM enrollment"])),
            ("Enrolled via DEP", opt(&mac["mdm"]["Enrolled via DEP"])),
            ("MDM server", opt(&mac["mdm"]["MDM server"])),
            ("Extension", opt(&device["extensionIdentifier"])),
            ("Device registered", opt(&device["registrationCompleted"])),
            ("Login type", opt(&device["loginType"])),
            ("Token endpoint", opt(&login["tokenEndpointURL"])),
            ("Issuer", opt(&login["issuer"])),
            ("User state", opt(&user["state"])),
            (
                "Login user name",
                opt(&user["userLoginConfiguration"]["loginUserName"]),
            ),
            ("Last login", opt(&user["lastLoginDate"])),
            ("SSO tokens received", opt(&tokens["received"])),
            ("SSO tokens expire", expires),
        ]));
        blocks.push(Block::Heading("Registered PSSO extensions".into()));
        blocks.push(Block::Table {
            headers: ["Identifier", "Version", "Path"]
                .map(str::to_owned)
                .to_vec(),
            rows: array(&mac["extensions"])
                .iter()
                .map(|e| {
                    let mut id = opt(&e["identifier"]);
                    if e["enabled"].as_bool() == Some(false) {
                        id.push(Span::Badge(Badge::new("Off", Tone::Danger)));
                    }
                    vec![id, opt(&e["version"]), opt(&e["path"])]
                })
                .collect(),
        });
        blocks.push(Block::Code {
            summary: "Full configuration, without keys and tokens".into(),
            text: serde_json::to_string_pretty(&serde_json::json!({
                "device": device, "login": login, "user": user, "tokens": tokens,
            }))
            .unwrap_or_default(),
        });

        let esso = &mac["esso"];
        let esso_blocks = if esso.is_null() {
            vec![Block::Intro(
                "No Extensible SSO profile is installed.".into(),
            )]
        } else {
            vec![
                Block::Intro(
                    "Which sign-ins macOS hands to the extension, so browsers and apps use the \
                     device's session."
                        .into(),
                ),
                list(vec![
                    ("Extension", opt(&esso["extensionIdentifier"])),
                    ("Team", opt(&esso["teamIdentifier"])),
                    ("Type", opt(&esso["type"])),
                    ("URLs", text(joined(&esso["urls"]))),
                    (
                        "Associated domains",
                        text(joined(&esso["associatedDomains"])),
                    ),
                    ("MDM authentik URL", opt(&esso["managedUrl"])),
                ]),
            ]
        };
        vec![
            card("Platform SSO", true, blocks),
            card("Extensible SSO", false, esso_blocks),
        ]
    }

    fn linux(r: &Value) -> Vec<Card> {
        let Some(linux) = r.get("linux") else {
            return Vec::new();
        };
        let module = |m: &Value| match str_of(&m["path"]) {
            Some(p) => code(p),
            None => vec![
                Span::Badge(Badge::new("Not installed", Tone::Danger)),
                Span::Muted(format!("Looked in {}", joined(&m["searched"]))),
            ],
        };
        let dir = &linux["directory"];
        let mut blocks = errors(&linux["errors"]);
        blocks.push(list(vec![
            ("sysd service", opt(&linux["sysdUnit"])),
            ("NSS module", module(&linux["nssModule"])),
            ("PAM module", module(&linux["pamModule"])),
            ("Current user", opt(&linux["currentUser"])),
            ("Is an authentik user", yes_no(&dir["currentUserListed"])),
            (
                "Directory",
                if dir.is_null() {
                    muted("-")
                } else {
                    text(format!(
                        "{} users, {} groups",
                        str_of(&dir["users"]).unwrap_or_default(),
                        str_of(&dir["groups"]).unwrap_or_default()
                    ))
                },
            ),
        ]));
        blocks.push(Block::Heading("/etc/nsswitch.conf".into()));
        blocks.push(Block::Table {
            headers: Vec::new(),
            rows: ["passwd", "group", "shadow"]
                .iter()
                .map(|db| {
                    vec![
                        text(*db),
                        code(str_of(&linux["nsswitch"][db]).unwrap_or_default()),
                    ]
                })
                .collect(),
        });
        blocks.push(Block::Heading("PAM services using pam_authentik.so".into()));
        let services = array(&linux["pamServices"]);
        blocks.push(if services.is_empty() {
            Block::Intro("None.".into())
        } else {
            Block::Table {
                headers: vec!["Service".into(), "Used for".into()],
                rows: services
                    .iter()
                    .map(|s| {
                        vec![
                            code(format!(
                                "/etc/pam.d/{}",
                                str_of(&s["service"]).unwrap_or_default()
                            )),
                            text(joined(&s["types"])),
                        ]
                    })
                    .collect(),
            }
        });
        vec![card("NSS and PAM", true, blocks)]
    }

    fn windows(r: &Value) -> Vec<Card> {
        let Some(win) = r.get("windows") else {
            return Vec::new();
        };
        let cp = &win["credentialProvider"];
        let caps = &win["cachedCapabilities"];
        let missing = joined(&cp["missing"]);
        let mut blocks = vec![list(vec![
            ("Registered", text(if cp.is_null() { "No" } else { "Yes" })),
            ("DLL", str_of(&cp["dll"]).map_or_else(|| muted("-"), code)),
            (
                "Missing files",
                if missing.is_empty() {
                    muted("-")
                } else {
                    vec![Span::Error(missing)]
                },
            ),
            ("Disabled", yes_no(&cp["disabled"])),
            ("Excluded by policy", yes_no(&cp["excludedByPolicy"])),
            (
                "WebView2 runtime",
                str_of(&win["webview2"]).map_or_else(|| badge("Not installed", Tone::Danger), text),
            ),
            (
                "Cached: interactive sign-in",
                yes_no(&caps["interactiveAuthAvailable"]),
            ),
            ("Cached: debug", yes_no(&caps["debug"])),
        ])];
        blocks.push(Block::Heading("Browser extension hosts".into()));
        blocks.push(Block::Table {
            headers: Vec::new(),
            rows: array(&win["nativeHosts"])
                .iter()
                .map(|h| match str_of(&h["manifest"]) {
                    Some(m) => vec![
                        opt(&h["browser"]),
                        code(m),
                        exists(h["exists"].as_bool() == Some(true)),
                    ],
                    None => vec![opt(&h["browser"]), muted("Not registered"), Vec::new()],
                })
                .collect(),
        });
        vec![card("Credential provider", true, blocks)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells() {
        assert_eq!(opt(&Value::Null), muted("-"));
        assert_eq!(opt(&serde_json::json!(true)), text("true"));
        assert_eq!(yes_no(&serde_json::json!(false)), text("No"));
        assert_eq!(joined(&serde_json::json!(["a", "b"])), "a, b");
    }
}
