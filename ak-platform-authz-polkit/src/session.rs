//! `PolkitAgentSession`: asks PAM for the password through polkit's privileged helper.

#![expect(unsafe_code, reason = "libpolkit-agent FFI")]

use std::ffi::{CString, NulError, c_char, c_int};

use gtk::glib::{self, gobject_ffi::GObject, prelude::*, translate::from_glib_full};

#[link(name = "polkit-gobject-1")]
unsafe extern "C" {
    fn polkit_unix_user_new(uid: c_int) -> *mut GObject;
    fn polkit_identity_to_string(identity: *mut GObject) -> *mut c_char;
}

#[link(name = "polkit-agent-1")]
unsafe extern "C" {
    fn polkit_agent_session_new(identity: *mut GObject, cookie: *const c_char) -> *mut GObject;
    fn polkit_agent_session_initiate(session: *mut GObject);
    fn polkit_agent_session_response(session: *mut GObject, response: *const c_char);
    fn polkit_agent_session_cancel(session: *mut GObject);
}

/// Name of the local account polkit wants authenticated, not the authentik one.
pub(crate) fn user_name(uid: u32) -> String {
    // SAFETY: as in [`Session::new`]; the string is newly allocated and owned by us.
    let identity: String = unsafe {
        let identity: glib::Object = from_glib_full(polkit_unix_user_new(uid.cast_signed()));
        from_glib_full(polkit_identity_to_string(identity.as_ptr()))
    };
    identity.trim_start_matches("unix-user:").to_owned()
}

/// What PAM wants from or tells the user.
pub(crate) enum Event {
    Ask {
        prompt: String,
        echo: bool,
    },
    Info(String),
    Error(String),
    /// Whether the user authenticated. Nothing comes after it.
    Completed(bool),
}

/// One attempt at authenticating.
pub(crate) struct Session(glib::Object);

impl Session {
    pub(crate) fn new(uid: u32, cookie: &str) -> Result<Self, NulError> {
        let cookie = CString::new(cookie)?;
        // SAFETY: both constructors return a new reference to a GObject; the identity is only
        // borrowed by the session constructor, which takes its own reference, and `cookie` is
        // copied. polkit's `uid` is a C int carrying the unsigned value's bits.
        let session = unsafe {
            let identity: glib::Object = from_glib_full(polkit_unix_user_new(uid.cast_signed()));
            from_glib_full(polkit_agent_session_new(identity.as_ptr(), cookie.as_ptr()))
        };
        Ok(Self(session))
    }

    pub(crate) fn start(&self, on_event: impl Fn(Event) + Clone + 'static) {
        let text = |values: &[glib::Value]| {
            values
                .get(1)
                .and_then(|v| v.get::<String>().ok())
                .unwrap_or_default()
        };
        let flag = |values: &[glib::Value], i: usize| {
            values.get(i).is_some_and(|v| v.get().unwrap_or(false))
        };
        let f = on_event.clone();
        self.0.connect_local("request", false, move |v| {
            f(Event::Ask {
                prompt: text(v),
                echo: flag(v, 2),
            });
            None
        });
        let f = on_event.clone();
        self.0.connect_local("show-info", false, move |v| {
            f(Event::Info(text(v)));
            None
        });
        let f = on_event.clone();
        self.0.connect_local("show-error", false, move |v| {
            f(Event::Error(text(v)));
            None
        });
        self.0.connect_local("completed", false, move |v| {
            on_event(Event::Completed(flag(v, 1)));
            None
        });
        // SAFETY: a live PolkitAgentSession, initiated once.
        unsafe { polkit_agent_session_initiate(self.0.as_ptr()) }
    }

    pub(crate) fn respond(&self, response: &str) {
        // An entry can't hold NUL; PAM rejects the empty answer if it ever does.
        let response = CString::new(response).unwrap_or_default();
        // SAFETY: a live PolkitAgentSession; the response is copied.
        unsafe { polkit_agent_session_response(self.0.as_ptr(), response.as_ptr()) }
    }

    pub(crate) fn cancel(&self) {
        // SAFETY: a live PolkitAgentSession.
        unsafe { polkit_agent_session_cancel(self.0.as_ptr()) }
    }
}
