//! authentik Agent for Windows, with a `WinUI` 3 interface.

// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod desktop;

fn main() {
    #[cfg(windows)]
    desktop::run();
}
