use ak_platform_authz::{AuthOutcome, AuthRecord};
use ak_platform_authz_caller::{CallerProcess, CodeSignature};
use chrono::{DateTime, Local};

use crate::ui::{Badge, Tone, profile::Avatar};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Allowed,
    Denied,
}

impl Filter {
    pub const ALL: [Self; 3] = [Self::All, Self::Allowed, Self::Denied];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Allowed => "Allowed",
            Self::Denied => "Denied",
        }
    }

    pub fn matches(self, r: &AuthRecord) -> bool {
        let allowed = matches!(r.outcome, AuthOutcome::Allowed);
        match self {
            Self::All => true,
            Self::Allowed => allowed,
            Self::Denied => !allowed,
        }
    }

    pub fn count(self, records: &[AuthRecord]) -> usize {
        records.iter().filter(|r| self.matches(r)).count()
    }
}

pub const fn outcome_badge(outcome: AuthOutcome) -> (&'static str, Tone) {
    match outcome {
        AuthOutcome::Allowed => ("Allowed", Tone::Success),
        AuthOutcome::Denied => ("Denied", Tone::Danger),
        AuthOutcome::Failed => ("Failed", Tone::Danger),
    }
}

/// Executable name of a command line, e.g. `claude` for `/usr/local/bin/claude --resume`.
pub fn exe_name(cmdline: &str) -> String {
    let first = cmdline.split(' ').next().unwrap_or_default();
    match first.rsplit(['/', '\\']).next() {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => cmdline.to_owned(),
    }
}

/// Only macOS and Windows report code signatures, so elsewhere a missing one says nothing.
pub fn signature_badge(sig: Option<&CodeSignature>) -> Option<Badge> {
    match sig {
        None if cfg!(any(target_os = "macos", windows)) => {
            Some(Badge::new("Unsigned", Tone::Warning))
        }
        None => None,
        Some(s) if !s.valid => Some(Badge::new("Invalid signature", Tone::Danger)),
        Some(_) => Some(Badge::new("Signed", Tone::Success)),
    }
}

/// Signer, team and identifier, one per line.
pub fn signature_tooltip(sig: Option<&CodeSignature>) -> String {
    let Some(sig) = sig else {
        return String::new();
    };
    [
        sig.signer.clone(),
        sig.team_id.as_ref().map(|t| format!("Team {t}")),
        sig.identifier.clone(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
}

/// One row of the authorizations list, collapsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// Shown in place of a missing icon.
    pub tile: String,
    pub icon: Option<Avatar>,
    pub pid: i64,
    pub action: String,
    pub target: String,
    pub profile: String,
    pub outcome: (&'static str, Tone),
    pub badges: Vec<(Badge, String)>,
    pub decision: &'static str,
    pub time: String,
    pub time_full: String,
}

impl Row {
    pub fn new(r: &AuthRecord) -> Self {
        let cmdline = r.parent_cmdline.as_ref().or(r.cmdline.as_ref());
        let app = r.caller.as_ref().and_then(|c| c.app.as_ref());
        let name = app.map_or_else(
            || cmdline.map_or_else(|| "Unknown process".to_owned(), |c| exe_name(c)),
            |a| a.name.clone(),
        );
        let mut badges = Vec::new();
        if let Some(caller) = &r.caller {
            if let Some(app) = app
                && let Some(process) = caller.chain.iter().find(|p| p.pid == app.pid)
                && let Some(b) = signature_badge(process.signature.as_ref())
            {
                badges.push((b, signature_tooltip(process.signature.as_ref())));
            }
            if let Some(agent) = &caller.ai_agent {
                badges.push((Badge::new(agent.name.clone(), Tone::Warning), String::new()));
            }
            if caller.unverified.is_some() {
                badges.push((Badge::new("Unverified", Tone::Warning), String::new()));
            }
            if caller.detached {
                badges.push((Badge::new("Detached", Tone::Warning), String::new()));
            }
        }
        let time = i64::try_from(r.time)
            .ok()
            .and_then(DateTime::from_timestamp_millis)
            .map(|t| t.with_timezone(&Local));
        Self {
            tile: name.chars().take(2).collect(),
            icon: app.and_then(|a| a.icon.as_deref()).and_then(Avatar::parse),
            name,
            pid: r.pid,
            action: r.action.to_owned(),
            target: r.target.clone(),
            profile: r.profile.clone().unwrap_or_else(|| "—".to_owned()),
            outcome: outcome_badge(r.outcome),
            badges,
            decision: match (r.outcome, r.cached) {
                (AuthOutcome::Failed, _) => "Prompt failed",
                (_, true) => "Remembered",
                (_, false) => "Prompted",
            },
            time: time.map_or_default(|t| t.format("%H:%M:%S").to_string()),
            time_full: time.map_or_default(|t| t.format("%b %-d, %Y, %H:%M:%S").to_string()),
        }
    }
}

/// A process of the caller chain, as the expanded row lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub name: String,
    /// `PID 1 · user`.
    pub meta: String,
    pub signature: Option<(Badge, String)>,
    pub signer: Option<String>,
    pub command: String,
}

impl Process {
    fn new(p: &CallerProcess) -> Self {
        let mut meta = format!("PID {}", p.pid);
        if let Some(user) = &p.user {
            meta.push_str(" · ");
            meta.push_str(user);
        }
        let command = if p.cmdline.is_empty() {
            p.exe.as_ref().map_or_default(|e| e.display().to_string())
        } else {
            p.cmdline.clone()
        };
        Self {
            name: p.name.clone(),
            meta,
            signature: signature_badge(p.signature.as_ref())
                .map(|b| (b, signature_tooltip(p.signature.as_ref()))),
            signer: p.signature.as_ref().and_then(|s| s.signer.clone()),
            command,
        }
    }
}

/// What the expanded row shows below the summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    pub request: Vec<(String, String)>,
    /// Warnings about how far the caller can be trusted.
    pub notices: Vec<String>,
    pub ai_agent: Option<String>,
    /// Bundle ID and path of the app.
    pub app: Option<String>,
    /// From the app down to the requesting process.
    pub chain: Vec<Process>,
    pub no_caller: bool,
}

impl Details {
    pub fn new(r: &AuthRecord) -> Self {
        let request = r
            .details
            .iter()
            .map(|d| (d.label.clone().into_owned(), d.value.clone()))
            .collect();
        let Some(c) = &r.caller else {
            return Self {
                request,
                notices: Vec::new(),
                ai_agent: None,
                app: None,
                chain: Vec::new(),
                no_caller: true,
            };
        };
        let mut notices = Vec::new();
        if let Some(u) = &c.unverified {
            notices.push(format!("Unverified: {u}."));
        }
        if c.detached {
            notices.push(
                "Started by a process that has since exited, so the app it came from is unknown."
                    .to_owned(),
            );
        }
        let ai_agent = c.ai_agent.as_ref().map(|a| match &a.session {
            Some(s) => format!("Requested by the AI agent {}, session {s}.", a.name),
            None => format!("Requested by the AI agent {}.", a.name),
        });
        if let Some(a) = &c.ai_agent
            && a.vendor_signed == Some(false)
        {
            notices.push(format!(
                "This process is named like {} but isn't signed by its vendor.",
                a.name
            ));
        }
        Self {
            request,
            notices,
            ai_agent,
            app: c.app.as_ref().map(|a| match &a.bundle_id {
                Some(id) => format!("{id} · {}", a.path.display()),
                None => a.path.display().to_string(),
            }),
            chain: c.chain.iter().rev().map(Process::new).collect(),
            no_caller: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_names() {
        assert_eq!(exe_name("/usr/local/bin/claude --resume"), "claude");
        assert_eq!(exe_name(r"C:\Program Files\x\code.exe"), "Program");
        assert_eq!(exe_name(r"C:\x\code.exe --flag"), "code.exe");
        assert_eq!(exe_name("ssh"), "ssh");
    }
}
