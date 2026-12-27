//! Presentation logic shared by the desktop frontends: what each page shows and how it's
//! labelled, independent of the UI toolkit drawing it.

use url::Url;

pub mod authz;
pub mod diagnostics;
pub mod mcp;
#[cfg(debug_assertions)]
pub mod mock;
pub mod profile;
pub mod settings;
pub mod ssh;

/// Deep link scheme the installers register.
pub const DEEP_LINK_SCHEME: &str = "io.goauthentik.platform:";

/// How a badge or status text is colored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Success,
    Warning,
    Danger,
    Muted,
    Primary,
}

/// A label and the tone it's shown in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub label: String,
    pub tone: Tone,
}

impl Badge {
    pub fn new<S: Into<String>>(label: S, tone: Tone) -> Self {
        Self {
            label: label.into(),
            tone,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Authorizations,
    Profiles,
    Ssh,
    Mcp,
    Domains,
    Settings,
    /// Only listed while the debug setting is on.
    Diagnostics,
}

impl Page {
    /// Navigation order; diagnostics is left out unless debug is on.
    pub fn navigation(debug: bool) -> Vec<Self> {
        let mut pages = vec![
            Self::Authorizations,
            Self::Profiles,
            Self::Ssh,
            Self::Mcp,
            Self::Domains,
            Self::Settings,
        ];
        if debug {
            pages.push(Self::Diagnostics);
        }
        pages
    }

    pub const fn tag(self) -> &'static str {
        match self {
            Self::Authorizations => "authorizations",
            Self::Profiles => "profiles",
            Self::Ssh => "ssh",
            Self::Mcp => "mcp",
            Self::Domains => "domains",
            Self::Settings => "settings",
            Self::Diagnostics => "diagnostics",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Authorizations => "Authorizations",
            Self::Profiles => "Profiles",
            Self::Ssh => "SSH Agent",
            Self::Mcp => "MCP",
            Self::Domains => "Domain",
            Self::Settings => "Settings",
            Self::Diagnostics => "Diagnostics",
        }
    }

    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::navigation(true).into_iter().find(|p| p.tag() == tag)
    }
}

/// A request from an `io.goauthentik.platform://` URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    /// Show the main window, on `page` if it's one deep links may open.
    Open { page: Option<Page> },
}

impl DeepLink {
    /// `None` for anything that isn't a known deep link.
    pub fn parse(url: &str) -> Option<Self> {
        if !url.starts_with(DEEP_LINK_SCHEME) {
            return None;
        }
        let url = Url::parse(url).ok()?;
        if url.host_str() != Some("open") {
            tracing::warn!("unknown deep link: {url}");
            return None;
        }
        // The page comes from outside, so diagnostics, hidden without debug, isn't accepted.
        let page = url
            .query_pairs()
            .find(|(k, _)| k == "page")
            .and_then(|(_, v)| Page::from_tag(&v))
            .filter(|p| *p != Page::Diagnostics);
        Some(Self::Open { page })
    }
}

/// Host of `url`, or `url` itself if it doesn't parse.
pub fn host_of(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_owned(),
            })
        })
        .unwrap_or_else(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_link_pages() {
        assert_eq!(
            DeepLink::parse("io.goauthentik.platform://open?page=ssh"),
            Some(DeepLink::Open {
                page: Some(Page::Ssh)
            })
        );
        assert_eq!(
            DeepLink::parse("io.goauthentik.platform://open?page=diagnostics"),
            Some(DeepLink::Open { page: None })
        );
        assert_eq!(DeepLink::parse("io.goauthentik.platform://other"), None);
        assert_eq!(DeepLink::parse("https://open"), None);
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://ak.example.com/x"), "ak.example.com");
        assert_eq!(host_of("http://localhost:9000"), "localhost:9000");
        assert_eq!(host_of("not a url"), "not a url");
    }
}
