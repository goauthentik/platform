use ak_platform::{
    log::{LevelFilter, set_log_level},
    storage::cfgmgr::schema::Config as ConfigSchema,
};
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
