#[swift_bridge::bridge]
mod ffi {
    #[swift_bridge(swift_repr = "struct")]
    struct AccessRequestFfi {
        title: String,
        message: String,
        requesting_app: String,
        app_bundle_path: String,
        badge_icon_path: String,
        authentik_host: String,
        username: String,
        profile_name: String,
        reason: String,
        command: String,
        caller_json: String,
        details_json: String,
        note: String,
    }

    extern "Swift" {
        fn authenticate_with_touchid(req: AccessRequestFfi) -> bool;
        fn is_touchid_available() -> bool;
    }
}

#[derive(Default)]
pub struct AccessRequest {
    /// The question the prompt asks, e.g. "Allow SSH sign-in?".
    pub title: String,
    /// One sentence on who wants what, below the title.
    pub message: String,
    pub requesting_app: String,
    /// `.app` bundle of the requesting app; its icon is shown in the prompt.
    pub app_bundle: Option<std::path::PathBuf>,
    /// authentik server the account is on, shown in the header.
    pub authentik_host: String,
    pub username: String,
    /// Name of the agent profile.
    pub profile_name: String,
    /// Shown by the system password dialog the prompt can fall back to.
    pub reason: String,
    /// Command line of what the user ran, e.g. `git push`.
    pub command: String,
    /// `ak_platform_authz_caller::Caller` as JSON: the process chain, signatures and
    /// warnings. Empty to show none.
    pub caller_json: String,
    /// `[{"label", "value"}]` the requester reported, e.g. the host and command of a remote
    /// sudo, shown as rows. Empty to show none.
    pub details_json: String,
    /// A caveat shown below the details. Empty to show none.
    pub note: String,
}

pub fn authenticate_with_touchid(req: AccessRequest) -> bool {
    // Embedded rather than a SwiftPM resource: a statically linked Swift library
    // has no resource bundle to load it from.
    let badge_temp = TempImageFile::write(&Some(include_bytes!("authentik.icns").to_vec()));

    ffi::authenticate_with_touchid(ffi::AccessRequestFfi {
        title: req.title,
        message: req.message,
        requesting_app: req.requesting_app,
        app_bundle_path: req
            .app_bundle
            .and_then(|p| p.to_str().map(str::to_string))
            .unwrap_or_default(),
        badge_icon_path: badge_temp.path(),
        authentik_host: req.authentik_host,
        username: req.username,
        profile_name: req.profile_name,
        reason: req.reason,
        command: req.command,
        caller_json: req.caller_json,
        details_json: req.details_json,
        note: req.note,
    })
}

pub fn is_touchid_available() -> bool {
    ffi::is_touchid_available()
}

struct TempImageFile(Option<std::path::PathBuf>);

impl TempImageFile {
    fn write(data: &Option<Vec<u8>>) -> Self {
        let bytes = match data.as_deref() {
            Some(b) if !b.is_empty() => b,
            _ => return Self(None),
        };
        static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("ak-touchid-{}-{}.png", std::process::id(), id));
        match std::fs::write(&path, bytes) {
            Ok(()) => Self(Some(path)),
            Err(_) => Self(None),
        }
    }

    fn path(&self) -> String {
        self.0
            .as_ref()
            .and_then(|p| p.to_str())
            .unwrap_or("")
            .to_string()
    }
}

impl Drop for TempImageFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}
