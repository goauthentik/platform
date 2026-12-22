use ak_platform::{
    log::{LevelFilter, set_log_level},
    storage::cfgmgr::schema::Config as ConfigSchema,
};
use ak_platform_facts::GatherOptions;
use eyre::Result;
use serde::{Deserialize, Deserializer, Serialize};

pub mod domain;
pub mod managed;

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
pub struct Config {
    pub debug: bool,
    #[serde(rename = "runtime")]
    pub runtime_dir: String,
    #[serde(rename = "domains")]
    pub domain_dir: String,
    /// Which device facts are collected and sent to authentik on check-in.
    /// Optional; everything is collected when unset.
    #[serde(default)]
    pub facts: GatherOptions,
    /// What a sign-in may set up for the local account it logs on to.
    #[serde(default)]
    pub accounts: AccountOptions,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct AccountOptions {
    /// Linux: create a user's missing home directory when their session opens.
    pub create_home: bool,
    /// Windows: create the local account of a user who has none on this device.
    /// Off by default, as it lets everyone the connector's policies allow sign in,
    /// not just people who were given an account.
    pub create_account: bool,
    /// Windows: show a sign-in tile that isn't tied to an account, on the service
    /// account or under "Other user". Without `create_account` it only signs in people
    /// whose account was set up by an earlier sign-in. Follows `create_account` when
    /// unset. Accounts are only ever created from this tile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_user_tile: Option<bool>,
    /// Whose authentik avatar becomes the picture of their local account. Never replaces a
    /// picture they picked themselves.
    #[serde(deserialize_with = "profile_picture_or_off")]
    pub profile_picture: ProfilePicture,
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfilePicture {
    #[default]
    Off,
    /// Only when a sign-in creates the account (Windows) or its home directory (Linux).
    New,
    /// On every sign-in, so changed avatars are picked up.
    All,
}

impl ProfilePicture {
    pub fn applies_to(self, new_account: bool) -> bool {
        match self {
            Self::Off => false,
            Self::New => new_account,
            Self::All => true,
        }
    }
}

/// A value this version doesn't know isn't worth rejecting the whole config for.
fn profile_picture_or_off<'de, D: Deserializer<'de>>(d: D) -> Result<ProfilePicture, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_else(|e| {
        tracing::warn!("ignoring accounts.profile_picture: {e}");
        ProfilePicture::Off
    }))
}

impl AccountOptions {
    pub fn shows_other_user_tile(&self) -> bool {
        self.other_user_tile.unwrap_or(self.create_account)
    }
}

impl Default for AccountOptions {
    fn default() -> Self {
        Self {
            create_home: true,
            create_account: false,
            other_user_tile: None,
            profile_picture: ProfilePicture::Off,
        }
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl ConfigSchema for Config {
    #[expect(clippy::unused_async_trait_impl, reason = "trait method is async")]
    async fn post_load(&mut self) -> Result<()> {
        // Only ever raises, so it can't undo `--debug`.
        if self.debug {
            set_log_level(LevelFilter::Trace);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ak_platform_facts::ProcessCollection;

    use super::{Config, ProfilePicture};

    #[test]
    fn facts_default_when_unset() {
        let cfg = serde_json::from_str::<Config>(
            r#"{"debug":false,"domains":"/etc/authentik/domains","runtime":"/var/run/authentik"}"#,
        );
        assert!(cfg.is_ok_and(|c| c.facts.processes == ProcessCollection::Full));
    }

    #[test]
    fn accounts_default_when_unset() {
        for accounts in ["", r#","accounts":{}"#] {
            let cfg = serde_json::from_str::<Config>(&format!(
                r#"{{"debug":false,"domains":"","runtime":""{accounts}}}"#
            ));
            assert!(cfg.is_ok_and(|c| c.accounts.create_home && !c.accounts.create_account));
        }
    }

    #[test]
    fn accounts_set() {
        let cfg = serde_json::from_str::<Config>(
            r#"{"debug":false,"domains":"","runtime":"",
                "accounts":{"create_home":false,"create_account":true}}"#,
        );
        assert!(cfg.is_ok_and(|c| !c.accounts.create_home && c.accounts.create_account));
    }

    #[test]
    fn other_user_tile_follows_create_account_when_unset() {
        for (accounts, expected) in [
            ("{}", false),
            (r#"{"create_account":true}"#, true),
            (r#"{"create_account":true,"other_user_tile":false}"#, false),
            (r#"{"other_user_tile":true}"#, true),
        ] {
            let cfg = serde_json::from_str::<Config>(&format!(
                r#"{{"debug":false,"domains":"","runtime":"","accounts":{accounts}}}"#
            ));
            assert!(
                cfg.is_ok_and(|c| c.accounts.shows_other_user_tile() == expected),
                "{accounts}"
            );
        }
    }

    #[test]
    fn profile_picture() {
        for (accounts, expected) in [
            ("{}", ProfilePicture::Off),
            (r#"{"profile_picture":"off"}"#, ProfilePicture::Off),
            (r#"{"profile_picture":"new"}"#, ProfilePicture::New),
            (r#"{"profile_picture":"all"}"#, ProfilePicture::All),
            (r#"{"profile_picture":"some"}"#, ProfilePicture::Off),
            (r#"{"profile_picture":true}"#, ProfilePicture::Off),
            (r#"{"profile_picture":null}"#, ProfilePicture::Off),
        ] {
            let cfg = serde_json::from_str::<Config>(&format!(
                r#"{{"debug":false,"domains":"","runtime":"","accounts":{accounts}}}"#
            ));
            assert!(
                cfg.is_ok_and(|c| c.accounts.profile_picture == expected),
                "{accounts}"
            );
        }
    }

    #[test]
    fn profile_picture_applies() {
        for (setting, new, existing) in [
            (ProfilePicture::Off, false, false),
            (ProfilePicture::New, true, false),
            (ProfilePicture::All, true, true),
        ] {
            assert_eq!(setting.applies_to(true), new);
            assert_eq!(setting.applies_to(false), existing);
        }
    }

    #[test]
    fn facts_processes() {
        for (value, expected) in [
            ("full", ProcessCollection::Full),
            ("executable", ProcessCollection::Executable),
            ("disabled", ProcessCollection::Disabled),
        ] {
            let cfg = serde_json::from_str::<Config>(&format!(
                r#"{{"debug":false,"domains":"","runtime":"","facts":{{"processes":"{value}"}}}}"#
            ));
            assert!(cfg.is_ok_and(|c| c.facts.processes == expected));
        }
    }

    #[test]
    fn facts_processes_invalid() {
        let cfg = serde_json::from_str::<Config>(
            r#"{"debug":false,"domains":"","runtime":"","facts":{"processes":"cmdline"}}"#,
        );
        assert!(cfg.is_err());
    }
}
