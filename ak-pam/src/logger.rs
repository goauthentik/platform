use std::{env, ffi::CStr};

use ak_platform::log::{LevelFilter, set_log_level, unix::log_hook};
use pam::{constants::PamFlag, module::PamHandle};

use crate::{pam_env::pam_list_env, username};

pub(crate) fn prelude(name: &str, pamh: &mut PamHandle, args: &[&CStr], _flags: PamFlag) {
    let args: Vec<_> = args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let level = if args.iter().any(|a| a == "debug") {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    };
    set_log_level(level);

    log_hook(name);
    tracing::debug!(
        "\tPAM args: {}",
        Vec::from_iter(args.iter().cloned()).join(", ")
    );
    tracing::debug!(
        "\tPAM env: {}",
        Vec::from_iter(pam_list_env(pamh).iter().cloned()).join(", ")
    );
    if let Ok(user) = username(pamh) {
        tracing::debug!("\tPAM user: {user}");
    }
    tracing::debug!(
        "\tProc env: {}",
        Vec::from_iter(env::vars().map(|(k, v)| format!("{k}={v}"))).join(", ")
    );
}
