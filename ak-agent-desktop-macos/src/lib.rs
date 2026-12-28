//! authentik Agent as a library for the `SwiftUI` app in `app/`, embedded via uniffi.
//!
//! [`core::AgentCore`] runs the agent and does what the pages ask for; [`types`] holds what they
//! show, converted from the presentation layer in [`ak_agent::ui`].
#![cfg(target_os = "macos")]

pub mod core;
pub mod settings;
pub mod types;

uniffi::setup_scaffolding!();
