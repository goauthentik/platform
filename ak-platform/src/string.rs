use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct PlatformString {
    windows: Option<String>,
    darwin: Option<String>,
    linux: Option<String>,
    android: Option<String>,
    fallback: String,
}

impl Default for PlatformString {
    fn default() -> Self {
        Self::new()
    }
}

impl PlatformString {
    pub fn new() -> Self {
        Self::new_with_default("")
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "public API, callers pass owned and borrowed values alike"
    )]
    pub fn new_with_default<T: ToString>(fallback: T) -> Self {
        Self {
            windows: None,
            darwin: None,
            linux: None,
            android: None,
            fallback: fallback.to_string(),
        }
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public API, callers pass owned and borrowed values alike"
    )]
    pub fn with_windows<T: ToString>(mut self, windows: T) -> Self {
        self.windows = Some(windows.to_string());
        self
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public API, callers pass owned and borrowed values alike"
    )]
    pub fn with_darwin<T: ToString>(mut self, darwin: T) -> Self {
        self.darwin = Some(darwin.to_string());
        self
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public API, callers pass owned and borrowed values alike"
    )]
    pub fn with_linux<T: ToString>(mut self, linux: T) -> Self {
        self.linux = Some(linux.to_string());
        self
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "public API, callers pass owned and borrowed values alike"
    )]
    pub fn with_android<T: ToString>(mut self, android: T) -> Self {
        self.android = Some(android.to_string());
        self
    }

    pub fn for_platform(self, name: &str) -> String {
        match name {
            "macos" => self.darwin.or(self.linux).unwrap_or(self.fallback),
            "windows" => self.windows.or(self.linux).unwrap_or(self.fallback),
            "linux" => self.linux.unwrap_or(self.fallback),
            "android" => self.android.or(self.linux).unwrap_or(self.fallback),
            _ => self.fallback,
        }
    }

    pub fn for_current(self) -> String {
        self.for_platform(std::env::consts::OS)
    }
}
