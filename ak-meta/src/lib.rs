use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, Ordering},
};

/// Attribute macro that initializes Sentry before starting a multi-threaded tokio
/// runtime and running the annotated `async fn main`, similar to `#[tokio::main]`.
pub use ak_meta_macros::main;
use sentry::{ClientInitGuard, ClientOptions};

const VERSION: &str = env!("AK_VERSION");
const BUILD_HASH: &str = env!("AK_BUILDHASH");
const TAG: &str = env!("AK_TAG");

pub fn version() -> String {
    let v = VERSION.to_owned();
    if v.is_empty() {
        return "Next".to_owned();
    }
    v
}

pub fn build_hash() -> String {
    BUILD_HASH.to_owned()
}

pub fn tag() -> String {
    TAG.to_owned()
}

pub fn full_version() -> String {
    let mut fw = version();
    if !build_hash().is_empty() && tag().is_empty() {
        let mut sh = build_hash();
        sh.truncate(8);
        fw += "-";
        fw += &sh;
    }
    fw
}

pub fn user_agent() -> String {
    format!("goauthentik.io/platform/{}", full_version())
}

pub fn build_url() -> String {
    format!(
        "https://github.com/goauthentik/platform/commit/{}",
        build_hash()
    )
}

/// All components report as one release; `sentry_init` tags which one sent the event.
pub fn sentry_options() -> ClientOptions {
    let release: Cow<'static, str> = Cow::Owned(format!("ak-platform@{}", full_version()));
    ClientOptions::new()
        .dsn("https://c83cdbb55c9bd568ecfa275932b6de17@o4504163616882688.ingest.us.sentry.io/4509208005312512")
        .release(release)
        .attach_stacktrace(true)
        .send_default_pii(false)
        .debug(false)
        .before_send(|e| ERROR_REPORTING.load(Ordering::Relaxed).then_some(e))
        .traces_sampler(|_| if ERROR_REPORTING.load(Ordering::Relaxed) { 0.3 } else { 0.0 })
}

static ERROR_REPORTING: AtomicBool = AtomicBool::new(true);

/// Checked per event, so it can follow configuration that's only loaded after `sentry_init`.
pub fn set_error_reporting(enabled: bool) {
    ERROR_REPORTING.store(enabled, Ordering::Relaxed);
}

/// Tags go on the scope rather than in `before_send` so transactions get them too.
/// Call before spawning threads: new threads copy the main scope when created.
pub fn sentry_init(component: &str, opts: ClientOptions) -> ClientInitGuard {
    let guard = sentry::init(opts);
    sentry::configure_scope(|s| s.set_tag("authentik.component", component));
    guard
}
