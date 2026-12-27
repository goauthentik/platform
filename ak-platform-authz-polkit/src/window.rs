//! The window: who is asking, for what, with which account, and the password to allow it.

use std::rc::Rc;

use adw::prelude::*;
use ak_platform_authz::{Caller, CallerApp, CallerProcess, sys::custom::CustomPrompt};
use gtk::{gdk, gio, glib, glib::clone, pango};

use crate::{APP_ID, RESOURCE_PATH, session};

/// Longer details scroll, keeping the buttons on small screens.
const MAX_DETAILS_HEIGHT: i32 = 340;

pub(crate) struct PromptWindow {
    window: adw::Window,
    info: adw::ActionRow,
    info_icon: gtk::Image,
    password: adw::PasswordEntryRow,
    /// For what PAM wants typed in the open, e.g. a one-time code.
    text: adw::EntryRow,
    spinner: gtk::Spinner,
    error: gtk::Label,
    deny: gtk::Button,
    allow: gtk::Button,
}

impl PromptWindow {
    pub(crate) fn new(prompt: &CustomPrompt, uid: u32) -> Self {
        let info = adw::ActionRow::builder()
            .use_markup(false)
            .title_lines(0)
            .visible(false)
            .build();
        let info_icon = gtk::Image::new();
        info.add_prefix(&info_icon);
        let user = session::user_name(uid);
        let password = adw::PasswordEntryRow::builder()
            .use_markup(false)
            .title(format!("Password for {user}"))
            .activates_default(true)
            .sensitive(false)
            .build();
        let text = adw::EntryRow::builder()
            .use_markup(false)
            .activates_default(true)
            .visible(false)
            .build();
        let spinner = gtk::Spinner::new();
        password.add_suffix(&spinner);
        let answer = Self::boxed_list();
        answer.append(&info);
        answer.append(&password);
        answer.append(&text);

        let error = Self::label("", &["error"]);
        error.set_visible(false);

        let deny = gtk::Button::builder().label("Deny").build();
        let allow = gtk::Button::builder()
            .label("Allow")
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        let buttons = gtk::Box::builder().homogeneous(true).spacing(12).build();
        buttons.append(&deny);
        buttons.append(&allow);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        content.append(&Self::intro(prompt));
        for warning in Self::warnings(&prompt.caller) {
            content.append(&Self::notice(
                "dialog-warning-symbolic",
                &warning,
                "warning",
            ));
        }
        content.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(MAX_DETAILS_HEIGHT)
                .child(&Self::details(prompt))
                .build(),
        );
        if !prompt.note.is_empty() {
            content.append(&Self::notice(
                "help-about-symbolic",
                &prompt.note,
                "dim-label",
            ));
        }
        content.append(&answer);
        content.append(&error);
        content.append(&buttons);

        let view = adw::ToolbarView::builder().content(&content).build();
        view.add_top_bar(&Self::header(prompt));
        let window = adw::Window::builder()
            .title("authentik access request")
            .icon_name(APP_ID)
            .default_width(460)
            .resizable(false)
            .content(&view)
            .default_widget(&allow)
            .build();

        Self {
            window,
            info,
            info_icon,
            password,
            text,
            spinner,
            error,
            deny,
            allow,
        }
    }

    pub(crate) fn connect_deny(&self, f: impl Fn() + 'static) {
        let f = Rc::new(f);
        self.deny.connect_clicked(clone!(
            #[strong]
            f,
            move |_| f()
        ));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(clone!(
            #[strong]
            f,
            move |_, key, _, _| {
                if key == gdk::Key::Escape {
                    f();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        self.window.add_controller(keys);
        self.window.connect_close_request(move |_| {
            f();
            glib::Propagation::Stop
        });
    }

    /// `f` gets what the user typed when they allow the request.
    pub(crate) fn connect_answer(&self, f: impl Fn(glib::GString) + 'static) {
        let (password, text) = (self.password.clone(), self.text.clone());
        let (spinner, error) = (self.spinner.clone(), self.error.clone());
        self.allow.connect_clicked(move |allow| {
            let answer = if text.is_visible() {
                text.text()
            } else {
                password.text()
            };
            // Until PAM asks again.
            allow.set_sensitive(false);
            password.set_sensitive(false);
            text.set_sensitive(false);
            spinner.set_spinning(true);
            error.set_visible(false);
            password.set_text("");
            text.set_text("");
            f(answer);
        });
    }

    pub(crate) fn present(&self) {
        self.window.present();
    }

    pub(crate) fn hide(&self) {
        self.window.set_visible(false);
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    pub(crate) fn ask(&self, prompt: &str, echo: bool) {
        self.password.set_visible(!echo);
        self.text.set_visible(echo);
        let prompt = prompt.trim().trim_end_matches(':');
        let row: &adw::PreferencesRow = if echo {
            self.text.upcast_ref()
        } else {
            self.password.upcast_ref()
        };
        // The title we set already names the user; PAM's plain prompt doesn't.
        if !prompt.is_empty() && prompt != "Password" {
            row.set_title(prompt);
        }
        row.set_sensitive(true);
        self.spinner.set_spinning(false);
        self.allow.set_sensitive(true);
        row.grab_focus();
    }

    pub(crate) fn show_info(&self, text: &str) {
        self.info.set_title(text);
        let icon = if text.to_lowercase().contains("finger") {
            "auth-fingerprint-symbolic"
        } else {
            "help-about-symbolic"
        };
        self.info_icon.set_icon_name(Some(icon));
        self.info.set_visible(true);
    }

    pub(crate) fn show_error(&self, text: &str) {
        self.spinner.set_spinning(false);
        self.info.set_visible(false);
        self.error.set_label(text);
        self.error.set_visible(true);
    }

    /// Says plainly that this is authentik asking, not the app or the desktop.
    fn header(prompt: &CustomPrompt) -> adw::HeaderBar {
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .title_widget(&adw::WindowTitle::new(
                "authentik access request",
                &prompt.authentik_host,
            ))
            .build();
        let logo = gtk::Image::from_resource(&format!("{RESOURCE_PATH}/logo.png"));
        logo.set_pixel_size(24);
        logo.set_margin_start(6);
        header.pack_start(&logo);
        header
    }

    fn intro(prompt: &CustomPrompt) -> gtk::Box {
        let intro = gtk::Box::builder().spacing(16).build();
        let icon = prompt
            .caller
            .app
            .as_ref()
            .and_then(Self::app_icon)
            .map_or_else(
                || gtk::Image::from_icon_name("application-x-executable"),
                |icon| gtk::Image::from_gicon(&icon),
            );
        icon.set_pixel_size(64);
        icon.set_valign(gtk::Align::Start);
        intro.append(&icon);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        text.append(&Self::label(&prompt.title, &["title-3"]));
        text.append(&Self::label(&prompt.message, &["dim-label"]));
        intro.append(&text);
        intro
    }

    /// From the user's icon theme, like in their launcher.
    fn app_icon(app: &CallerApp) -> Option<gio::Icon> {
        let id = format!("{}.desktop", app.bundle_id.as_ref()?);
        gio::AppInfo::all()
            .iter()
            .find(|a| a.id().is_some_and(|i| i == id))?
            .icon()
    }

    fn warnings(caller: &Caller) -> Vec<String> {
        let unverified = caller
            .unverified
            .as_ref()
            .map(|why| format!("Couldn't verify the caller: {why}."));
        let detached = caller.detached.then(|| {
            "Started by a process that has since exited, so the app it came from is unknown."
                .to_owned()
        });
        unverified.into_iter().chain(detached).collect()
    }

    fn details(prompt: &CustomPrompt) -> gtk::ListBox {
        let list = Self::boxed_list();
        list.append(&Self::property("Application", &prompt.requesting_app));
        for detail in &prompt.details {
            let row = Self::property(&detail.label, &detail.value);
            row.add_css_class("command");
            list.append(&row);
        }
        if !prompt.command.is_empty() {
            let row = Self::property("Command", &prompt.command);
            row.add_css_class("command");
            list.append(&row);
        }
        if let Some(agent) = &prompt.caller.ai_agent {
            let row = Self::property("AI agent", &agent.name);
            row.set_tooltip_text(
                agent
                    .session
                    .as_ref()
                    .map(|s| format!("Session {s}"))
                    .as_deref(),
            );
            // So a request from an AI agent stands out.
            let icon = gtk::Image::from_icon_name("ak-ai-agent-symbolic");
            icon.add_css_class("warning");
            row.add_suffix(&icon);
            list.append(&row);
        }
        if !prompt.username.is_empty() {
            let row = Self::property("authentik user", &prompt.username);
            let avatar = adw::Avatar::new(32, Some(&prompt.username), true);
            avatar.add_css_class("authentik");
            row.add_prefix(&avatar);
            if !prompt.profile_name.is_empty() {
                row.add_suffix(&Self::suffix(&prompt.profile_name, &["dim-label"]));
            }
            list.append(&row);
        }
        if !prompt.caller.chain.is_empty() {
            list.append(&Self::chain(&prompt.caller.chain));
        }
        list
    }

    /// Every process from the app down to the one that connected.
    fn chain(chain: &[CallerProcess]) -> adw::ExpanderRow {
        let names: Vec<_> = chain.iter().rev().map(|p| p.name.as_str()).collect();
        let row = adw::ExpanderRow::builder()
            .use_markup(false)
            .title("Started by")
            .subtitle(names.join(" › "))
            .subtitle_lines(1)
            .css_classes(["chain"])
            .build();
        for process in chain.iter().rev() {
            let command = if process.cmdline.is_empty() {
                process
                    .exe
                    .as_ref()
                    .map_or_default(|e| e.display().to_string())
            } else {
                process.cmdline.clone()
            };
            let child = adw::ActionRow::builder()
                .use_markup(false)
                .title(&process.name)
                .subtitle(&command)
                .subtitle_lines(2)
                .subtitle_selectable(true)
                .tooltip_text(&command)
                .css_classes(["command"])
                .build();
            let mut meta = format!("PID {}", process.pid);
            if let Some(user) = &process.user {
                meta = format!("{meta} · {user}");
            }
            child.add_suffix(&Self::suffix(&meta, &["dim-label", "caption"]));
            row.add_row(&child);
        }
        row
    }

    fn property(title: &str, value: &str) -> adw::ActionRow {
        adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(value)
            .subtitle_lines(6)
            .subtitle_selectable(true)
            .css_classes(["property"])
            .build()
    }

    fn boxed_list() -> gtk::ListBox {
        gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build()
    }

    fn notice(icon: &str, text: &str, class: &str) -> gtk::Box {
        let notice = gtk::Box::builder().spacing(8).css_classes([class]).build();
        let icon = gtk::Image::from_icon_name(icon);
        icon.set_valign(gtk::Align::Start);
        notice.append(&icon);
        notice.append(&Self::label(text, &["caption"]));
        notice
    }

    fn suffix(text: &str, classes: &[&str]) -> gtk::Label {
        gtk::Label::builder()
            .label(text)
            .css_classes(classes.to_vec())
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build()
    }

    fn label(text: &str, classes: &[&str]) -> gtk::Label {
        gtk::Label::builder()
            .label(text)
            .css_classes(classes.to_vec())
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .build()
    }
}
