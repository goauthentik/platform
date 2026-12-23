use std::fs::File;

use eyre::{Context as _, Result};
use log::{LevelFilter, Log, Metadata, Record};
use simplelog::{ConfigBuilder, WriteLogger};
use syslog::{BasicLogger, Formatter3164};

// syslog's BasicLogger only writes the message, so the target has to be part of it
struct SyslogLogger {
    inner: BasicLogger,
}

impl Log for SyslogLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &Record<'_>) {
        self.inner.log(
            &Record::builder()
                .metadata(record.metadata().clone())
                .args(format_args!("{}: {}", record.target(), record.args()))
                .build(),
        );
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

pub fn init_log(name: &str) -> Result<Box<dyn Log>> {
    let formatter = Formatter3164 {
        // local syslog sockets don't expect a hostname, journald logs the header as message text
        hostname: None,
        process: name.into(),
        ..Default::default()
    };
    match syslog::unix(formatter) {
        Ok(logger) => Ok(Box::new(SyslogLogger {
            inner: BasicLogger::new(logger),
        })),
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
        ConfigBuilder::new()
            .set_target_level(LevelFilter::Error)
            .build(),
        file,
    ))
}
