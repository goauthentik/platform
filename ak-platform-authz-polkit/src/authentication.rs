//! One `BeginAuthentication` call, from showing the window to the reply.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use ak_platform_authz::sys::custom::CustomPrompt;
use gtk::{
    gio::DBusMethodInvocation,
    glib::{self, clone},
};

use crate::{
    agent::{ERROR_CANCELLED, ERROR_FAILED},
    session::{Event, Session},
    window::PromptWindow,
};

pub(crate) struct Authentication {
    window: PromptWindow,
    uid: u32,
    cookie: String,
    session: RefCell<Option<Session>>,
    /// Taken by the reply.
    invocation: Cell<Option<DBusMethodInvocation>>,
    /// The user answered in this session, so failing it is worth another try.
    answered: Cell<bool>,
    /// PAM said itself why this session failed.
    explained: Cell<bool>,
}

impl Authentication {
    pub(crate) fn start(
        prompt: &CustomPrompt,
        uid: u32,
        cookie: String,
        invocation: DBusMethodInvocation,
    ) -> Rc<Self> {
        let this = Rc::new(Self {
            window: PromptWindow::new(prompt, uid),
            uid,
            cookie,
            session: RefCell::default(),
            invocation: Cell::new(Some(invocation)),
            answered: Cell::default(),
            explained: Cell::default(),
        });
        this.window.connect_deny(clone!(
            #[weak]
            this,
            move || this.cancel()
        ));
        this.window.connect_answer(clone!(
            #[weak]
            this,
            move |answer| {
                this.answered.set(true);
                if let Some(session) = &*this.session.borrow() {
                    session.respond(&answer);
                }
            }
        ));
        this.window.present();
        this.start_session();
        this
    }

    fn start_session(self: &Rc<Self>) {
        self.answered.set(false);
        self.explained.set(false);
        let session = match Session::new(self.uid, &self.cookie) {
            Ok(session) => session,
            Err(e) => {
                self.finish(Err((ERROR_FAILED, &e.to_string())));
                return;
            }
        };
        session.start(clone!(
            #[weak(rename_to = this)]
            self,
            move |event| this.on_event(event)
        ));
        self.session.replace(Some(session));
    }

    fn on_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::Ask { prompt, echo } => self.window.ask(&prompt, echo),
            Event::Info(text) => self.window.show_info(&text),
            Event::Error(text) => {
                self.explained.set(true);
                self.window.show_error(&text);
            }
            Event::Completed(true) => self.finish(Ok(())),
            Event::Completed(false) if self.answered.get() => {
                if !self.explained.get() {
                    self.window
                        .show_error("That didn't work. Please try again.");
                }
                // The session is still emitting the signal that got us here.
                glib::idle_add_local_once(clone!(
                    #[weak(rename_to = this)]
                    self,
                    move || {
                        if this.window.is_visible() {
                            this.start_session();
                        }
                    }
                ));
            }
            // PAM never asked anything, so it would only fail again.
            Event::Completed(false) => {
                self.finish(Err((ERROR_FAILED, "authentication failed")));
            }
        }
    }

    pub(crate) fn cancel(&self) {
        self.finish(Err((ERROR_CANCELLED, "dismissed by the user")));
        if let Some(session) = &*self.session.borrow() {
            session.cancel();
        }
    }

    /// Only the first result counts; cancelling a session completes it once more.
    fn finish(&self, result: Result<(), (&str, &str)>) {
        let Some(invocation) = self.invocation.take() else {
            return;
        };
        self.window.hide();
        match result {
            Ok(()) => invocation.return_value(None),
            Err((name, message)) => invocation.return_dbus_error(name, message),
        }
    }
}
