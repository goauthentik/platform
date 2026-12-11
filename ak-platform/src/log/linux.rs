use std::fs::File;

use eyre::{Context as _, Result};
use log::{LevelFilter, Log};
use simplelog::{Config, WriteLogger};
use syslog::{BasicLogger, Formatter3164};

pub fn init_log(name: &str) -> Result<Box<dyn Log>> {
    let formatter = Formatter3164 {
        process: name.into(),
        ..Default::default()
    };
    match syslog::unix(formatter) {
        Ok(logger) => Ok(Box::new(BasicLogger::new(logger))),
        Err(e) => {
            log::warn!("unable to connect to syslog: {e:?}");
            build_file_log(&format!("/var/log/authentik/{name}.log"))
        }
    }
}

fn build_file_log(path: &str) -> Result<Box<dyn Log>> {
    let file = File::create(path).with_context(|| format!("Failed to open {path}"))?;
    Ok(WriteLogger::new(
        LevelFilter::Trace,
        Config::default(),
        file,
    ))
}
