use eventlog::EventLog;
use eyre::Result;
use log::Log;

pub fn init_log(name: &str) -> Result<Box<dyn Log>> {
    Ok(Box::new(EventLog::new(name, log::Level::Trace)?))
}
