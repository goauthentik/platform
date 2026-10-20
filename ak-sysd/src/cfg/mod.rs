use ak_platform::{
    log::{LevelFilter, set_log_level},
    storage::cfgmgr::schema::Config as ConfigSchema,
};
use ak_platform_facts::GatherOptions;
use eyre::Result;
use serde::{Deserialize, Serialize};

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

    use super::Config;

    #[test]
    fn facts_default_when_unset() {
        let cfg = serde_json::from_str::<Config>(
            r#"{"debug":false,"domains":"/etc/authentik/domains","runtime":"/var/run/authentik"}"#,
        );
        assert!(cfg.is_ok_and(|c| c.facts.processes == ProcessCollection::Full));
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
