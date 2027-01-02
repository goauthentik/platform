//! Dialog that sets up a profile with the OAuth device flow, or signs in to one again.

use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::{
    ctx::{AppEvent, Ctx},
    rt::Bg,
    widgets,
};

const DEFAULT_URL: &str = if cfg!(debug_assertions) {
    "http://localhost:9000"
} else {
    ""
};

struct Form {
    url: adw::EntryRow,
    name: adw::EntryRow,
    client_id: adw::EntryRow,
    app_slug: adw::EntryRow,
}

impl Form {
    fn entry(title: &str, text: &str) -> adw::EntryRow {
        adw::EntryRow::builder().title(title).text(text).build()
    }

    fn new() -> Self {
        let url = Self::entry("authentik URL", DEFAULT_URL);
        url.set_input_purpose(gtk::InputPurpose::Url);
        Self {
            url,
            name: Self::entry("Profile name", "default"),
            client_id: Self::entry("Client ID", "authentik-cli"),
            app_slug: Self::entry("Application slug", "authentik-cli"),
        }
    }

    fn rows(&self) -> [&adw::EntryRow; 4] {
        [&self.url, &self.name, &self.client_id, &self.app_slug]
    }

    fn valid(&self) -> bool {
        let url_ok =
            url::Url::parse(&self.url.text()).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
        url_ok && self.rows().iter().all(|r| !r.text().trim().is_empty())
    }
}

pub(crate) struct ProfileSetup {
    ctx: Rc<Ctx>,
    dialog: adw::Dialog,
    /// Unset when signing in to `reauth` again.
    form: Option<Form>,
    reauth: Option<String>,
    cancel: gtk::Button,
    submit: gtk::Button,
    status: gtk::Label,
    error: gtk::Label,
}

impl ProfileSetup {
    /// Fires [`AppEvent::Refresh`] once the profile is saved.
    pub(crate) fn present(ctx: &Rc<Ctx>, parent: &impl IsA<gtk::Widget>, reauth: Option<String>) {
        let title = if reauth.is_some() {
            "Sign in again"
        } else {
            "Add profile"
        };
        let cancel = gtk::Button::with_label("Cancel");
        let submit = gtk::Button::builder()
            .label("Continue")
            .css_classes(["suggested-action"])
            .build();
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&submit);

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        let form = if let Some(name) = &reauth {
            body.append(&widgets::markup(
                &format!(
                    "Sign in to profile <b>{}</b> again in your browser to continue.",
                    glib::markup_escape_text(name)
                ),
                &[],
            ));
            None
        } else {
            let form = Form::new();
            let list = widgets::boxed_list();
            for r in form.rows() {
                list.append(r);
            }
            body.append(&list);
            Some(form)
        };
        let status = widgets::text("", &["dim-label", "caption"]);
        status.set_visible(false);
        let error = widgets::text("", &["error", "caption"]);
        error.set_selectable(true);
        error.set_visible(false);
        body.append(&status);
        body.append(&error);

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&body));
        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(460)
            .child(&view)
            .build();

        let this = Rc::new(Self {
            ctx: Rc::clone(ctx),
            dialog,
            form,
            reauth,
            cancel,
            submit,
            status,
            error,
        });
        this.connect();
        // The handlers only hold weak references; the open dialog keeps its state alive.
        this.dialog.connect_closed(glib::clone!(
            #[strong]
            this,
            move |_| tracing::trace!(reauth = ?this.reauth, "profile setup closed")
        ));
        this.dialog.present(Some(parent));
        // Nothing to fill in, so go straight to the browser.
        if this.reauth.is_some() {
            this.submit();
        }
    }

    fn connect(self: &Rc<Self>) {
        self.cancel.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.dialog.close();
            }
        ));
        self.submit.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.submit()
        ));
        if let Some(form) = &self.form {
            for r in form.rows() {
                r.connect_changed(glib::clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| this.validate()
                ));
                r.connect_entry_activated(glib::clone!(
                    #[weak(rename_to = this)]
                    self,
                    move |_| {
                        if this.submit.is_sensitive() {
                            this.submit();
                        }
                    }
                ));
            }
            self.validate();
        }
    }

    fn validate(&self) {
        self.submit
            .set_sensitive(self.form.as_ref().is_none_or(Form::valid));
    }

    fn set_busy(&self, busy: bool) {
        self.dialog.set_can_close(!busy);
        self.cancel.set_sensitive(!busy);
        self.submit.set_sensitive(!busy);
        if let Some(form) = &self.form {
            for r in form.rows() {
                r.set_sensitive(!busy);
            }
        }
        if busy {
            let b = gtk::Box::builder().spacing(6).build();
            b.append(&gtk::Spinner::builder().spinning(true).build());
            b.append(&gtk::Label::new(Some("Authenticating…")));
            self.submit.set_child(Some(&b));
        } else {
            self.submit.set_label("Continue");
            self.validate();
        }
    }

    fn submit(self: &Rc<Self>) {
        self.set_busy(true);
        self.error.set_visible(false);

        // The device flow's URL: opened in the browser and shown as a fallback link.
        let (url_tx, url_rx) = async_channel::bounded::<String>(1);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                while let Ok(url) = url_rx.recv().await {
                    widgets::open_uri(&url);
                    this.status.set_markup(&format!(
                        "Waiting for authentication… If your browser didn't open, <a \
                         href=\"{}\">open this link</a>.",
                        glib::markup_escape_text(&url)
                    ));
                    this.status.set_visible(true);
                }
            }
        ));
        let on_url = move |u: url::Url| {
            url_tx
                .try_send(u.to_string())
                .map_err(|e| eyre::eyre!("{e}"))
        };

        let agent = self.ctx.agent.clone();
        let reauth = self.reauth.clone();
        let fields = self.form.as_ref().map(|f| {
            (
                f.name.text().trim().to_owned(),
                f.url.text().trim().to_owned(),
                f.client_id.text().trim().to_owned(),
                f.app_slug.text().trim().to_owned(),
            )
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let res = Bg::run(async move {
                    match (reauth, fields) {
                        (Some(name), _) => agent.reauth(&name, on_url).await,
                        (None, Some((name, url, client_id, slug))) => {
                            agent.login(&name, url, client_id, slug, on_url).await
                        }
                        (None, None) => Ok(()),
                    }
                })
                .await;
                this.set_busy(false);
                this.status.set_visible(false);
                match res {
                    Ok(()) => {
                        this.dialog.force_close();
                        this.ctx.send(AppEvent::Refresh);
                    }
                    Err(e) => {
                        this.error.set_label(&format!("{e:#}"));
                        this.error.set_visible(true);
                    }
                }
            }
        ));
    }
}
