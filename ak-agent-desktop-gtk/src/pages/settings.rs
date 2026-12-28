//! The agent's settings. Each change is saved right away, as GNOME's preferences are.

use std::{cell::RefCell, rc::Rc};

use adw::prelude::*;
use ak_agent::{
    config::Settings,
    ui::settings::{
        AGENT_TUNNEL, BUILTIN_PASSTHROUGH, CUSTOM_PROMPT, DEBUG, Editor, FALLBACK_PATH, REMEMBER,
        SERVE_SSH, Section, Toggle, UPDATE_CHECK, remember_path,
    },
};
use gtk::glib;

use super::PageView;
use crate::{
    ctx::{AppEvent, Ctx},
    rt::Bg,
    widgets::{self, PageFrame},
};

const LOCKED: &str = "Managed by your administrator.";

pub(crate) struct SettingsPage {
    ctx: Rc<Ctx>,
    frame: PageFrame,
    editor: RefCell<Option<Editor>>,
    system_socket: RefCell<Option<String>>,
    error: gtk::Label,
    /// Only editable while there's a fallback agent.
    extra_hosts: RefCell<Option<gtk::Widget>>,
}

impl SettingsPage {
    pub(crate) fn new(ctx: &Rc<Ctx>) -> Rc<Self> {
        let error = widgets::text("", &["error"]);
        error.set_visible(false);
        Rc::new(Self {
            ctx: Rc::clone(ctx),
            frame: PageFrame::new("These settings apply to all profiles on this device."),
            editor: RefCell::default(),
            system_socket: RefCell::default(),
            error,
            extra_hosts: RefCell::default(),
        })
    }

    /// Saves what `change` makes of the user's settings.
    fn save(self: &Rc<Self>, change: impl FnOnce(&Editor) -> eyre::Result<Settings>) {
        let Some(user) = self.editor.borrow().as_ref().map(change) else {
            return;
        };
        let agent = self.ctx.agent.clone();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let (res, editor) = Bg::run(async move {
                    let res = match user {
                        Ok(user) => agent.set_settings(user).await,
                        Err(e) => Err(e),
                    };
                    (res, Editor::new(&agent.settings_view().await))
                })
                .await;
                if let Some(w) = this.extra_hosts.borrow().as_ref() {
                    w.set_sensitive(
                        !editor.fallback_socket().is_empty() && !editor.locked(FALLBACK_PATH),
                    );
                }
                *this.editor.borrow_mut() = Some(editor);
                match res {
                    Ok(()) => this.error.set_visible(false),
                    Err(e) => {
                        this.error.set_label(&format!("{e:#}"));
                        this.error.set_visible(true);
                        // The control already shows the value that wasn't saved.
                        this.render();
                    }
                }
                // The debug setting shows or hides the Diagnostics page.
                this.ctx.send(AppEvent::Refresh);
            }
        ));
    }

    fn switch(self: &Rc<Self>, editor: &Editor, t: &'static Toggle) -> adw::SwitchRow {
        let locked = editor.locked(t.path);
        let subtitle = if locked {
            format!("{}\n{LOCKED}", t.hint)
        } else {
            t.hint.to_owned()
        };
        let row = adw::SwitchRow::builder()
            .title(t.label)
            .subtitle(glib::markup_escape_text(&subtitle))
            .active(editor.toggle(t))
            .sensitive(!locked)
            .build();
        row.connect_active_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |r| {
                let on = r.is_active();
                this.save(|e| e.with_toggle(t, on));
            }
        ));
        row
    }

    /// Seconds an answer is remembered; empty means the default.
    fn duration(
        self: &Rc<Self>,
        editor: &Editor,
        path: [&'static str; 4],
        default: u64,
    ) -> gtk::Entry {
        let entry = gtk::Entry::builder()
            .text(editor.user_u64(&path).map_or_default(|v| v.to_string()))
            .placeholder_text(default.to_string())
            .input_purpose(gtk::InputPurpose::Digits)
            .width_chars(7)
            .max_width_chars(7)
            .valign(gtk::Align::Center)
            .xalign(1.0)
            .build();
        if let Some(max) = editor.policy_u64(&path) {
            entry.set_tooltip_text(Some(&format!("At most {max}s.")));
        }
        let save = glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |entry: &gtk::Entry| {
                let text = entry.text();
                let secs = text.trim().parse::<u64>().ok();
                if secs.is_none() && !text.trim().is_empty() {
                    entry.add_css_class("error");
                    return;
                }
                entry.remove_css_class("error");
                let current = this
                    .editor
                    .borrow()
                    .as_ref()
                    .and_then(|e| e.user_u64(&path));
                if current != secs {
                    this.save(|e| e.with(&path, secs.map(Into::into)));
                }
            }
        );
        entry.connect_activate(save.clone());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(
            #[weak]
            entry,
            move |_| save(&entry)
        ));
        entry.add_controller(focus);
        entry
    }

    fn remember_group(self: &Rc<Self>, editor: &Editor) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(Section::Remember.title())
            .description(
                "Seconds an answer to a prompt is reused for the same app. Leave empty for the \
                 default.",
            )
            .build();
        let header = gtk::Box::builder().spacing(12).build();
        for label in ["Allowed", "Denied"] {
            header.append(
                &gtk::Label::builder()
                    .label(label)
                    .width_chars(7)
                    .xalign(1.0)
                    .css_classes(["caption-heading", "dim-label"])
                    .build(),
            );
        }
        group.set_header_suffix(Some(&header));
        for (op, label, allow, deny) in REMEMBER {
            let row = adw::ActionRow::builder().title(label).build();
            row.add_suffix(&self.duration(editor, remember_path(op, "allow"), allow));
            row.add_suffix(&self.duration(editor, remember_path(op, "deny"), deny));
            group.add(&row);
        }
        group
    }

    /// A row with the title and hint above a full-width editor, like a stacked form field.
    fn stacked_row(
        title: &str,
        hint: &str,
        locked: bool,
        editor: &impl IsA<gtk::Widget>,
    ) -> gtk::ListBoxRow {
        let b = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .margin_top(10)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        b.append(&widgets::text(title, &[]));
        b.append(&widgets::text(hint, &["dim-label", "caption"]));
        if locked {
            b.append(&widgets::text(LOCKED, &["warning", "caption"]));
        }
        editor.set_margin_top(6);
        b.append(editor);
        gtk::ListBoxRow::builder()
            .child(&b)
            .activatable(false)
            .sensitive(!locked)
            .build()
    }

    fn ssh_group(self: &Rc<Self>, editor: &Editor) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(Section::Ssh.title())
            .build();
        group.add(&self.switch(editor, &SERVE_SSH));
        group.add(&self.switch(editor, &AGENT_TUNNEL));

        let locked = editor.locked(FALLBACK_PATH);
        let current_socket = editor.fallback_socket();
        let socket = gtk::Entry::builder()
            .text(&current_socket)
            .placeholder_text(self.system_socket.borrow().clone().unwrap_or_default())
            .css_classes(["monospace"])
            .build();
        let save_socket = glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |e: &gtk::Entry| {
                let path = e.text().trim().to_owned();
                let changed = this
                    .editor
                    .borrow()
                    .as_ref()
                    .is_some_and(|e| e.fallback_socket() != path);
                if changed {
                    this.save(|e| e.with_fallback(Some(path), None));
                }
            }
        );
        socket.connect_activate(save_socket.clone());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(
            #[weak]
            socket,
            move |_| save_socket(&socket)
        ));
        socket.add_controller(focus);
        group.add(&Self::stacked_row(
            "Fallback agent socket",
            "Hosts not managed by authentik, such as github.com, are forwarded to this agent. \
             Leave empty to not forward them.",
            locked,
            &socket,
        ));

        let buffer = gtk::TextBuffer::new(None);
        buffer.set_text(&editor.extra_passthrough_hosts());
        let text = gtk::TextView::builder()
            .buffer(&buffer)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(8)
            .right_margin(8)
            .height_request(80)
            .css_classes(["card"])
            .build();
        let apply = gtk::Button::builder()
            .label("Apply")
            .halign(gtk::Align::End)
            .margin_top(6)
            .build();
        apply.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            buffer,
            move |_| {
                let (start, end) = buffer.bounds();
                let hosts = buffer.text(&start, &end, false);
                this.save(|e| e.with_fallback(None, Some(&hosts)));
            }
        ));
        let hosts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        hosts.append(&text);
        hosts.append(&apply);
        let row = Self::stacked_row(
            "Extra passthrough hosts",
            "One known_hosts line per host, e.g. the output of ssh-keyscan host.example.com.",
            locked,
            &hosts,
        );
        hosts.set_sensitive(!current_socket.is_empty());
        *self.extra_hosts.borrow_mut() = Some(hosts.upcast());
        group.add(&row);

        group.add(&self.switch(editor, &BUILTIN_PASSTHROUGH));
        group
    }

    fn render(self: &Rc<Self>) {
        self.frame.clear();
        let Some(editor) = self.editor.borrow().clone() else {
            return;
        };
        self.frame.add(&self.error);
        self.frame.add(&self.remember_group(&editor));
        self.frame.add(&self.ssh_group(&editor));

        let general = adw::PreferencesGroup::builder()
            .title(Section::General.title())
            .build();
        general.add(&self.switch(&editor, &UPDATE_CHECK));
        general.add(&self.switch(&editor, &DEBUG));
        self.frame.add(&general);

        let experimental = adw::PreferencesGroup::builder()
            .title(Section::Experimental.title())
            .description("These features may change or go away in any release.")
            .build();
        experimental.add(&self.switch(&editor, &CUSTOM_PROMPT));
        self.frame.add(&experimental);
    }
}

#[expect(clippy::missing_trait_methods, reason = "no header bar buttons")]
impl PageView for SettingsPage {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn refresh(self: Rc<Self>) {
        let agent = self.ctx.agent.clone();
        glib::spawn_future_local(async move {
            let (editor, ssh) = Bg::run(async move {
                let ssh = ak_agent::ssh::status::config(&agent).await.ok();
                (Editor::new(&agent.settings_view().await), ssh)
            })
            .await;
            *self.system_socket.borrow_mut() = ssh.and_then(|c| c.system_socket_path);
            // Saving refreshes the window too; only redraw for changes made elsewhere, so
            // the row being edited keeps its focus.
            let changed = self.editor.borrow().as_ref() != Some(&editor);
            *self.editor.borrow_mut() = Some(editor);
            if changed {
                self.render();
            }
        });
    }
}
