use ak_platform::generated::agent_ctrl::ProfileStatus;
use base64::Engine as _;
use chrono::{DateTime, Local, TimeDelta, Utc};

use crate::{
    agent::ProfileView,
    ui::{Badge, Tone, host_of},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenewalStatus {
    Active,
    Expiring,
    Expired,
    Disconnected,
}

impl RenewalStatus {
    pub fn at(next_renew: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Self {
        let Some(next) = next_renew else {
            return Self::Disconnected;
        };
        let left = next - now;
        if left < TimeDelta::zero() {
            Self::Expired
        } else if left < TimeDelta::minutes(30) {
            Self::Expiring
        } else {
            Self::Active
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "Valid",
            Self::Expiring => "Expiring soon",
            Self::Expired => "Needs renewal",
            Self::Disconnected => "Not connected",
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Active => Tone::Success,
            Self::Expiring => Tone::Warning,
            Self::Expired => Tone::Danger,
            Self::Disconnected => Tone::Muted,
        }
    }
}

/// An avatar as an image source can take it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Avatar {
    Url(String),
    /// Decoded `data:` URL.
    Data {
        mime: String,
        bytes: Vec<u8>,
    },
}

impl Avatar {
    /// `None` for an empty or undecodable avatar.
    pub fn parse(avatar: &str) -> Option<Self> {
        if avatar.is_empty() {
            return None;
        }
        let Some(data) = avatar.strip_prefix("data:") else {
            return Some(Self::Url(avatar.to_owned()));
        };
        let (meta, payload) = data.split_once(',')?;
        let (mime, base64) = match meta.strip_suffix(";base64") {
            Some(mime) => (mime, true),
            None => (meta, false),
        };
        let bytes = if base64 {
            base64::engine::general_purpose::STANDARD
                .decode(payload)
                .ok()?
        } else {
            let mut bytes = Vec::with_capacity(payload.len());
            let mut rest = payload.as_bytes();
            while let Some((&b, tail)) = rest.split_first() {
                let hex = tail
                    .get(..2)
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                if let (b'%', Some(decoded)) = (b, hex) {
                    bytes.push(decoded);
                    rest = tail.get(2..).unwrap_or_default();
                } else {
                    bytes.push(b);
                    rest = tail;
                }
            }
            bytes
        };
        Some(Self::Data {
            mime: mime.to_owned(),
            bytes,
        })
    }

    pub fn is_svg(&self) -> bool {
        match self {
            Self::Url(u) => u.split('?').next().is_some_and(|p| {
                std::path::Path::new(p)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
            }),
            Self::Data { mime, .. } => mime.starts_with("image/svg"),
        }
    }
}

/// A profile as the desktop app shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSummary {
    pub name: String,
    pub username: String,
    pub authentik_url: String,
    pub host: String,
    pub status: ProfileStatus,
    pub dpop_bound: bool,
    pub last_renewed: Option<DateTime<Utc>>,
    pub next_renew: Option<DateTime<Utc>>,
    pub avatar: Option<Avatar>,
}

impl ProfileSummary {
    /// Sorted by name, like every list of profiles in the app.
    pub fn from_views(views: Vec<ProfileView>) -> Vec<Self> {
        let mut profiles: Vec<_> = views.into_iter().map(Self::from).collect();
        profiles.sort_by(|a, b| a.name.cmp(&b.name));
        profiles
    }

    pub fn needs_reauth(&self) -> bool {
        self.status == ProfileStatus::ReauthRequired
    }

    fn failed(&self) -> bool {
        matches!(
            self.status,
            ProfileStatus::Failed | ProfileStatus::ReauthRequired
        )
    }

    pub fn renewal(&self) -> RenewalStatus {
        RenewalStatus::at(self.next_renew, Utc::now())
    }

    /// The status badge on the profiles page.
    pub fn status_badge(&self) -> Badge {
        match self.status {
            ProfileStatus::ReauthRequired => Badge::new("Session expired", Tone::Danger),
            ProfileStatus::Failed => Badge::new("Renewal failed", Tone::Danger),
            _ => {
                let r = self.renewal();
                Badge::new(r.label(), r.tone())
            }
        }
    }

    /// `user · host` shown under the profile name and in the header.
    pub fn account(&self) -> String {
        format!("{} · {}", self.username, self.host)
    }

    /// Status shown next to the account in the header, e.g. `Valid · Key-bound`.
    pub fn header_status(&self) -> Badge {
        let renewal = self.renewal();
        let failed = self.failed();
        let mut status = if failed {
            "Session expired"
        } else {
            renewal.label()
        }
        .to_owned();
        if self.dpop_bound {
            status.push_str(" · Key-bound");
        }
        let bad = failed
            || matches!(
                renewal,
                RenewalStatus::Expired | RenewalStatus::Disconnected
            );
        Badge::new(status, if bad { Tone::Danger } else { Tone::Muted })
    }

    pub const fn session_key(&self) -> &'static str {
        if self.dpop_bound {
            "Bound to this device"
        } else {
            "Not bound"
        }
    }
}

impl From<ProfileView> for ProfileSummary {
    fn from(v: ProfileView) -> Self {
        let p = v.profile;
        let ts = |t: Option<pbjson_types::Timestamp>| {
            let t = t?;
            DateTime::from_timestamp(t.seconds, u32::try_from(t.nanos).ok()?)
        };
        Self {
            host: host_of(&p.authentik_url),
            status: ProfileStatus::try_from(p.status).unwrap_or(ProfileStatus::Unspecified),
            last_renewed: ts(p.last_renewed),
            next_renew: ts(p.next_renew),
            avatar: Avatar::parse(&v.avatar),
            name: p.name,
            username: p.username,
            authentik_url: p.authentik_url,
            dpop_bound: p.dpop_bound,
        }
    }
}

/// A date and time in local time, `-` when unset.
pub fn format_date_time(t: Option<DateTime<Utc>>) -> String {
    t.map_or_else(
        || "—".to_owned(),
        |t| {
            t.with_timezone(&Local)
                .format("%b %-d, %Y, %H:%M:%S")
                .to_string()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renewal_status() {
        let now = Utc::now();
        assert_eq!(RenewalStatus::at(None, now), RenewalStatus::Disconnected);
        assert_eq!(
            RenewalStatus::at(Some(now - TimeDelta::seconds(1)), now),
            RenewalStatus::Expired
        );
        assert_eq!(
            RenewalStatus::at(Some(now + TimeDelta::minutes(5)), now),
            RenewalStatus::Expiring
        );
        assert_eq!(
            RenewalStatus::at(Some(now + TimeDelta::hours(5)), now),
            RenewalStatus::Active
        );
    }

    #[test]
    fn avatars() {
        assert_eq!(Avatar::parse(""), None);
        assert_eq!(
            Avatar::parse("https://x/a.png"),
            Some(Avatar::Url("https://x/a.png".into()))
        );
        assert_eq!(
            Avatar::parse("data:image/png;base64,aGk="),
            Some(Avatar::Data {
                mime: "image/png".into(),
                bytes: b"hi".to_vec()
            })
        );
        let svg = Avatar::parse("data:image/svg+xml;charset=utf-8,%3Csvg a=\"1+1\"%3E").unwrap();
        assert!(svg.is_svg());
        assert_eq!(
            svg,
            Avatar::Data {
                mime: "image/svg+xml;charset=utf-8".into(),
                bytes: b"<svg a=\"1+1\">".to_vec()
            }
        );
    }
}
