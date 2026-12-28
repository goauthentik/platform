//! Desktop notifications over `org.freedesktop.Notifications`.
//!
//! `GNotification` would need a desktop file named after the app ID; this works for any
//! install.

use gtk::{gio, glib, prelude::*};

pub(crate) struct Notifier;

impl Notifier {
    pub(crate) fn show(title: &str, body: &str) {
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
            tracing::warn!("failed to show notification: no session bus");
            return;
        };
        let hints = glib::VariantDict::new(None);
        let args = (
            crate::WINDOW_TITLE,
            0_u32,
            "authentik-agent-desktop",
            title,
            body,
            Vec::<String>::new(),
            hints.end(),
            -1_i32,
        )
            .to_variant();
        bus.call(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            None::<&gio::Cancellable>,
            |res| {
                if let Err(e) = res {
                    tracing::warn!("failed to show notification: {e}");
                }
            },
        );
    }
}
