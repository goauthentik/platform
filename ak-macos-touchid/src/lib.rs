#[swift_bridge::bridge]
mod ffi {
    #[swift_bridge(swift_repr = "struct")]
    struct AccessRequestFfi {
        title: String,
        requesting_app: String,
        app_bundle_path: String,
        accent_color: u32,
        profile_name: String,
        profile_email: String,
        profile_username: String,
        profile_groups: String,
        profile_avatar_path: String,
        badge_icon_path: String,
        reason: String,
        command: String,
        caller_json: String,
    }

    extern "Swift" {
        fn authenticate_with_touchid(req: AccessRequestFfi) -> bool;
        fn is_touchid_available() -> bool;
    }
}

pub struct AccessRequest {
    pub title: String,
    pub requesting_app: String,
    /// `.app` bundle of the requesting app; its icon is shown in the prompt.
    pub app_bundle: Option<std::path::PathBuf>,
    pub accent_color: u32,
    pub profile_name: String,
    pub profile_email: String,
    pub profile_username: String,
    pub profile_groups: String,
    pub profile_avatar: Option<Vec<u8>>,
    pub reason: String,
    /// Command line of what the user ran, e.g. `git push`.
    pub command: String,
    /// `ak_platform_authz_caller::Caller` as JSON: the process chain, signatures and
    /// warnings. Empty to show none.
    pub caller_json: String,
}

impl Default for AccessRequest {
    fn default() -> Self {
        Self {
            title: "authentik Access Requested".to_string(),
            requesting_app: String::new(),
            app_bundle: None,
            accent_color: 0xFD4B2D,
            profile_name: String::new(),
            profile_email: String::new(),
            profile_username: String::new(),
            profile_groups: String::new(),
            profile_avatar: None,
            reason: String::new(),
            command: String::new(),
            caller_json: String::new(),
        }
    }
}

pub fn authenticate_with_touchid(req: AccessRequest) -> bool {
    let avatar_temp = TempImageFile::write(&req.profile_avatar);
    // Embedded rather than a SwiftPM resource: a statically linked Swift library
    // has no resource bundle to load it from.
    let badge_temp = TempImageFile::write(&Some(include_bytes!("authentik.icns").to_vec()));

    ffi::authenticate_with_touchid(ffi::AccessRequestFfi {
        title: req.title,
        requesting_app: req.requesting_app,
        app_bundle_path: req
            .app_bundle
            .and_then(|p| p.to_str().map(str::to_string))
            .unwrap_or_default(),
        accent_color: req.accent_color,
        profile_name: req.profile_name,
        profile_email: req.profile_email,
        profile_username: req.profile_username,
        profile_groups: req.profile_groups,
        profile_avatar_path: avatar_temp.path(),
        badge_icon_path: badge_temp.path(),
        reason: req.reason,
        command: req.command,
        caller_json: req.caller_json,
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
