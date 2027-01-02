//! What the pages show, as types that can cross into Swift.

use std::collections::HashMap;

use ak_agent::{
    ssh::status::{SshConfig, SshStatusResponse},
    ui::{self, authz, diagnostics, mcp, profile},
};
use ak_platform::client::domain;
use ak_platform_authz::{AuthOutcome, AuthRecord};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Tone {
    Success,
    Warning,
    Danger,
    Muted,
    Primary,
}

impl From<ui::Tone> for Tone {
    fn from(t: ui::Tone) -> Self {
        match t {
            ui::Tone::Success => Self::Success,
            ui::Tone::Warning => Self::Warning,
            ui::Tone::Danger => Self::Danger,
            ui::Tone::Muted => Self::Muted,
            ui::Tone::Primary => Self::Primary,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Badge {
    pub label: String,
    pub tone: Tone,
    /// More about it, shown on hover; empty without any.
    pub help: String,
}

impl Badge {
    fn with_help((badge, help): (ui::Badge, String)) -> Self {
        Self {
            help,
            ..badge.into()
        }
    }
}

impl From<ui::Badge> for Badge {
    fn from(b: ui::Badge) -> Self {
        Self {
            label: b.label,
            tone: b.tone.into(),
            help: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Avatar {
    Url { url: String },
    Data { bytes: Vec<u8> },
}

impl From<profile::Avatar> for Avatar {
    fn from(a: profile::Avatar) -> Self {
        match a {
            profile::Avatar::Url(url) => Self::Url { url },
            profile::Avatar::Data { bytes, .. } => Self::Data { bytes },
        }
    }
}

/// A label and its value.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Outcome {
    Allowed,
    Denied,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CallerProcess {
    pub name: String,
    pub meta: String,
    pub signature: Option<Badge>,
    pub signer: Option<String>,
    pub command: String,
}

impl From<authz::Process> for CallerProcess {
    fn from(p: authz::Process) -> Self {
        Self {
            name: p.name,
            meta: p.meta,
            signature: p.signature.map(Badge::with_help),
            signer: p.signer,
            command: p.command,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Authorization {
    /// Stays the same between calls, so the list keeps its selection.
    pub id: String,
    /// When it was requested, in milliseconds since the epoch.
    pub timestamp: u64,
    pub name: String,
    pub icon: Option<Avatar>,
    pub pid: i64,
    pub action: String,
    pub target: String,
    pub profile: String,
    pub outcome: Outcome,
    pub outcome_label: String,
    pub badges: Vec<Badge>,
    pub decision: String,
    pub time: String,
    pub time_full: String,
    pub request: Vec<Fact>,
    pub notices: Vec<String>,
    pub ai_agent: Option<String>,
    pub app: Option<String>,
    /// The process that asked and those that started it, outermost first.
    pub chain: Vec<CallerProcess>,
}

impl Authorization {
    pub fn list(records: &[AuthRecord]) -> Vec<Self> {
        // Requests can share everything the ID is made of. Counting from the oldest keeps the IDs
        // of existing ones when new ones come in at the front.
        let mut seen: HashMap<String, u32> = HashMap::new();
        let mut list: Vec<_> = records
            .iter()
            .rev()
            .map(|r| {
                let key = format!("{}-{}-{}-{}", r.time, r.pid, r.action, r.target);
                let n = seen.entry(key.clone()).or_default();
                *n += 1;
                Self::new(r, format!("{key}-{n}"))
            })
            .collect();
        list.reverse();
        list
    }

    fn new(r: &AuthRecord, id: String) -> Self {
        let row = authz::Row::new(r);
        let details = authz::Details::new(r);
        Self {
            id,
            timestamp: r.time,
            name: row.name,
            icon: row.icon.map(Avatar::from),
            pid: row.pid,
            action: row.action,
            target: row.target,
            profile: row.profile,
            outcome: match r.outcome {
                AuthOutcome::Allowed => Outcome::Allowed,
                AuthOutcome::Denied => Outcome::Denied,
                AuthOutcome::Failed => Outcome::Failed,
            },
            outcome_label: row.outcome.0.to_owned(),
            badges: row.badges.into_iter().map(Badge::with_help).collect(),
            decision: row.decision.to_owned(),
            time: row.time,
            time_full: row.time_full,
            request: details
                .request
                .into_iter()
                .map(|(label, value)| Fact { label, value })
                .collect(),
            notices: details.notices,
            ai_agent: details.ai_agent,
            app: details.app,
            chain: details.chain.into_iter().map(CallerProcess::from).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Profile {
    pub name: String,
    pub account: String,
    pub authentik_url: String,
    pub avatar: Option<Avatar>,
    pub status: Badge,
    pub needs_reauth: bool,
    pub key_bound: bool,
    pub session_key: String,
    pub last_renewed: String,
    pub next_renewal: String,
}

impl From<profile::ProfileSummary> for Profile {
    fn from(p: profile::ProfileSummary) -> Self {
        Self {
            account: p.account(),
            status: p.status_badge().into(),
            needs_reauth: p.needs_reauth(),
            key_bound: p.dpop_bound,
            session_key: p.session_key().to_owned(),
            last_renewed: profile::format_date_time(p.last_renewed),
            next_renewal: profile::format_date_time(p.next_renew),
            avatar: p.avatar.map(Avatar::from),
            name: p.name,
            authentik_url: p.authentik_url,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Profiles {
    pub profiles: Vec<Profile>,
    pub active: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ProfileSocket {
    pub profile: String,
    pub snippet: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PassthroughHost {
    pub host: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Ssh {
    pub status: Badge,
    pub hint: String,
    /// The agent SSH uses for other hosts.
    pub other_agent: Option<String>,
    pub config_snippet: String,
    pub shell_snippet: String,
    pub profile_sockets: Vec<ProfileSocket>,
    pub fallback_intro: String,
    pub hosts_intro: String,
    pub hosts: Vec<PassthroughHost>,
}

impl Ssh {
    pub fn new(
        config: &SshConfig,
        status: &SshStatusResponse,
        settings: &ak_agent::config::Settings,
    ) -> Self {
        let (hint, other_agent) = ui::ssh::status_hint(status);
        let fallback = ui::ssh::Fallback::new(config, settings);
        Self {
            status: ui::ssh::status_badge(status.status).into(),
            hint: hint.to_owned(),
            other_agent,
            config_snippet: ui::ssh::ssh_config_snippet(&config.socket_path),
            shell_snippet: ui::ssh::shell_snippet(&config.socket_path),
            profile_sockets: config
                .profile_socket_paths
                .iter()
                .map(|(name, path)| ProfileSocket {
                    profile: name.clone(),
                    snippet: ui::ssh::profile_snippet(path),
                })
                .collect(),
            fallback_intro: fallback.intro(),
            hosts_intro: fallback.hosts_intro().to_owned(),
            hosts: fallback
                .hosts
                .into_iter()
                .map(|(host, source)| PassthroughHost {
                    host,
                    source: source.to_owned(),
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Inline {
    Text { text: String },
    Code { text: String },
    Strong { text: String },
    Snippet { text: String },
}

impl From<mcp::Inline> for Inline {
    fn from(i: mcp::Inline) -> Self {
        match i {
            mcp::Inline::Text(text) => Self::Text { text },
            mcp::Inline::Code(text) => Self::Code { text },
            mcp::Inline::Strong(text) => Self::Strong { text },
            mcp::Inline::Snippet(text) => Self::Snippet { text },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct McpClient {
    pub name: String,
    pub install_url: Option<String>,
    pub docs_url: String,
    pub steps: Vec<Vec<Inline>>,
}

impl From<mcp::Client> for McpClient {
    fn from(c: mcp::Client) -> Self {
        Self {
            name: c.name.to_owned(),
            install_url: c.install,
            docs_url: c.docs.to_owned(),
            steps: c
                .steps
                .into_iter()
                .map(|s| s.into_iter().map(Inline::from).collect())
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Domain {
    pub name: String,
    pub url: String,
    pub host: String,
    pub managed: bool,
    pub healthy: Option<bool>,
}

impl Domain {
    /// A device is joined to one domain in practice; with more, this is the active one.
    pub fn joined(domains: Vec<domain::Domain>) -> Option<Self> {
        let i = domains.iter().position(|d| d.active).unwrap_or(0);
        domains.into_iter().nth(i).map(|d| Self {
            host: ui::host_of(&d.url),
            name: d.name,
            url: d.url,
            managed: d.managed,
            healthy: d.healthy,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Versions {
    pub agent: String,
    pub sysd: Option<String>,
    pub sysd_error: Option<String>,
    pub update: Option<Update>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Update {
    pub version: String,
    pub changelog_url: String,
}

impl From<ak_platform::version::Versions> for Versions {
    fn from(v: ak_platform::version::Versions) -> Self {
        Self {
            agent: v.agent,
            sysd: v.sysd.version,
            sysd_error: v.sysd.error,
            update: v.update.map(|u| Update {
                version: u.version,
                changelog_url: u.changelog_url,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Span {
    Text { text: String },
    Code { text: String },
    Muted { text: String },
    Error { text: String },
    Badge { badge: Badge },
}

impl Span {
    fn cell(cell: diagnostics::Cell) -> Vec<Self> {
        cell.into_iter()
            .map(|s| match s {
                diagnostics::Span::Text(text) => Self::Text { text },
                diagnostics::Span::Code(text) => Self::Code { text },
                diagnostics::Span::Muted(text) => Self::Muted { text },
                diagnostics::Span::Error(text) => Self::Error { text },
                diagnostics::Span::Badge(b) => Self::Badge { badge: b.into() },
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ListItem {
    pub label: String,
    pub value: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Block {
    Intro {
        text: String,
    },
    Error {
        text: String,
    },
    Heading {
        text: String,
    },
    List {
        items: Vec<ListItem>,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Code {
        summary: String,
        text: String,
    },
}

impl From<diagnostics::Block> for Block {
    fn from(b: diagnostics::Block) -> Self {
        match b {
            diagnostics::Block::Intro(text) => Self::Intro { text },
            diagnostics::Block::Error(text) => Self::Error { text },
            diagnostics::Block::Heading(text) => Self::Heading { text },
            diagnostics::Block::List(items) => Self::List {
                items: items
                    .into_iter()
                    .map(|(label, value)| ListItem {
                        label,
                        value: Span::cell(value),
                    })
                    .collect(),
            },
            diagnostics::Block::Table { headers, rows } => Self::Table {
                headers,
                rows: rows
                    .into_iter()
                    .map(|r| r.into_iter().map(Span::cell).collect())
                    .collect(),
            },
            diagnostics::Block::Code { summary, text } => Self::Code { summary, text },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Card {
    pub title: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Check {
    pub badge: Badge,
    pub title: String,
    pub detail: String,
    /// Registering this app with Launch Services again fixes it.
    pub reregister: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Diagnostics {
    pub summary: Badge,
    pub checks: Vec<Check>,
    pub cards: Vec<Card>,
    pub logs_intro: String,
    /// Label of the switch adding the OS's related logs.
    pub logs_system: Option<String>,
    /// The report as copied to the clipboard.
    pub export: String,
}

impl From<diagnostics::Page> for Diagnostics {
    fn from(p: diagnostics::Page) -> Self {
        Self {
            summary: p.checks_badge().into(),
            export: p.export(),
            checks: p
                .checks
                .into_iter()
                .map(|c| Check {
                    badge: c.badge.into(),
                    title: c.title,
                    detail: c.detail,
                    reregister: c.action.as_deref() == Some("reregister"),
                })
                .collect(),
            cards: p
                .cards
                .into_iter()
                .map(|c| Card {
                    title: c.title,
                    blocks: c.blocks.into_iter().map(Block::from).collect(),
                })
                .collect(),
            logs_intro: p.logs.intro.to_owned(),
            logs_system: p.logs.system.map(str::to_owned),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Page {
    Authorizations,
    Profiles,
    Ssh,
    Mcp,
    Domains,
    Settings,
    Diagnostics,
}

impl From<ui::Page> for Page {
    fn from(p: ui::Page) -> Self {
        match p {
            ui::Page::Authorizations => Self::Authorizations,
            ui::Page::Profiles => Self::Profiles,
            ui::Page::Ssh => Self::Ssh,
            ui::Page::Mcp => Self::Mcp,
            ui::Page::Domains => Self::Domains,
            ui::Page::Settings => Self::Settings,
            ui::Page::Diagnostics => Self::Diagnostics,
        }
    }
}

/// Asks to show the window, on `page` if there is one.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DeepLink {
    pub page: Option<Page>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(name: &str, active: bool) -> domain::Domain {
        domain::Domain {
            name: name.to_owned(),
            url: "https://id.example.com:9443/if/".to_owned(),
            managed: false,
            healthy: Some(true),
            active,
        }
    }

    #[test]
    fn active_domain_wins() {
        let d = Domain::joined(vec![domain("a", false), domain("b", true)]).unwrap();
        assert_eq!(d.name, "b");
        assert_eq!(d.host, "id.example.com:9443");
        assert_eq!(
            Domain::joined(vec![domain("a", false)]).map(|d| d.name),
            Some("a".to_owned())
        );
        assert_eq!(Domain::joined(Vec::new()), None);
    }

    #[test]
    fn authorization_ids_are_unique_and_stable() {
        let record = ui::mock::authorizations().swap_remove(0);
        let before = Authorization::list(&[record.clone(), record.clone()]);
        assert_ne!(before[0].id, before[1].id);
        let after = Authorization::list(&[record.clone(), record.clone(), record]);
        assert_eq!(before[0].id, after[1].id);
        assert_eq!(before[1].id, after[2].id);
    }
}
