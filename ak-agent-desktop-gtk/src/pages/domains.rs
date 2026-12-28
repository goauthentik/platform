//! The domain this device is joined to, and joining and leaving it. Both need an administrator.

use std::{cell::Cell, rc::Rc};

use adw::prelude::*;
use ak_agent::ui::{Tone, host_of};
use ak_platform::client::domain::{self, Domain};
use gtk::glib;

use super::PageView;
use crate::{
    ctx::Ctx,
    rt::Bg,
    widgets::{self, PageFrame},
};

const WAITING_FOR_ADMIN: &str = "Waiting for an administrator…";

pub(crate) struct Domains {
    window: adw::ApplicationWindow,
    frame: PageFrame,
    busy: Cell<bool>,
}

impl Domains {
    pub(crate) fn new(_ctx: &Rc<Ctx>, window: &adw::ApplicationWindow) -> Rc<Self> {
        Rc::new(Self {
            window: window.clone(),
            frame: PageFrame::new(
                "The authentik instance this device is joined to, which manages logins to it. \
                 Joining or leaving asks for an administrator.",
            ),
            busy: Cell::new(false),
        })
    }

    /// What sysd accepts as a domain name.
    fn valid_name(name: &str) -> bool {
        let mut chars = name.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
    }

    fn render(self: &Rc<Self>, domains: Result<Vec<Domain>, String>) {
        self.frame.clear();
        let (domains, error) = match domains {
            Ok(d) => (d, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        // A device is joined to one domain in practice; with more, show the active one.
        let shown = domains
            .iter()
            .find(|d| d.active)
            .or_else(|| domains.first());
        if let Some(d) = shown {
            self.frame.add(&self.domain(d, error.as_deref()));
        } else {
            let join = widgets::pill("Join domain");
            join.connect_clicked(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |_| this.join_dialog()
            ));
            let page = widgets::status_page(
                "ak-enterprise-symbolic",
                "Not joined to a domain",
                "Your authentik administrator can give you an enrollment token for this device.",
                Some(join.upcast_ref()),
            );
            self.frame.add(&page);
            if let Some(e) = error {
                self.frame.add(&widgets::text(&e, &["error"]));
            }
        }
    }

    fn domain(self: &Rc<Self>, d: &Domain, error: Option<&str>) -> gtk::Box {
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let list = widgets::boxed_list();

        let icon = gtk::Image::builder()
            .icon_name("ak-enterprise-symbolic")
            .pixel_size(28)
            .css_classes(["dim-label"])
            .build();
        let who = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        who.append(&widgets::text(&d.name, &["title-3"]));
        who.append(&widgets::text(&host_of(&d.url), &["dim-label"]));
        let badges = gtk::Box::builder().spacing(4).build();
        if let Some(h) = d.healthy {
            badges.append(&if h {
                widgets::tone_badge("Healthy", Tone::Success)
            } else {
                widgets::tone_badge("Unhealthy", Tone::Danger)
            });
        }
        if d.managed {
            badges.append(&widgets::tone_badge("Managed", Tone::Muted));
        }
        who.append(&badges);

        let open = gtk::Button::builder()
            .label("Open authentik")
            .valign(gtk::Align::Center)
            .build();
        let url = d.url.clone();
        open.connect_clicked(move |_| widgets::open_uri(&url));
        let leave = gtk::Button::builder()
            .label(if self.busy.get() {
                WAITING_FOR_ADMIN
            } else {
                "Leave"
            })
            .valign(gtk::Align::Center)
            .sensitive(!self.busy.get() && !d.managed)
            .css_classes(["destructive-action"])
            .build();
        if d.managed {
            leave.set_tooltip_text(Some("Managed by your organization"));
        }
        let name = d.name.clone();
        leave.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.confirm_leave(name.clone())
        ));

        let head = gtk::Box::builder()
            .spacing(16)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        head.append(&icon);
        head.append(&who);
        head.append(&open);
        head.append(&leave);
        list.append(
            &gtk::ListBoxRow::builder()
                .child(&head)
                .activatable(false)
                .build(),
        );
        list.append(&widgets::property("Server", &d.url));
        list.append(&widgets::property(
            "Logins",
            &format!("Users of {} can log in to this device", d.name),
        ));
        outer.append(&list);
        if let Some(e) = error {
            outer.append(&widgets::text(e, &["error"]));
        }
        outer
    }

    fn confirm_leave(self: &Rc<Self>, name: String) {
        let dialog = adw::AlertDialog::new(
            Some(&format!("Leave “{name}”?")),
            Some(&format!(
                "Users of {name} can no longer log in to this device. This asks for an \
                 administrator."
            )),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("leave", "Leave")]);
        dialog.set_response_appearance("leave", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let window = self.window.clone();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                if dialog.choose_future(Some(&window)).await == "leave" {
                    this.run(async move { domain::leave(name).await }).await;
                }
            }
        ));
    }

    /// Runs `action` with the page marked busy, then shows the result.
    async fn run<F>(self: &Rc<Self>, action: F) -> bool
    where
        F: Future<Output = eyre::Result<()>> + Send + 'static,
    {
        self.busy.set(true);
        Rc::clone(self).refresh();
        let res = Bg::run(action).await;
        self.busy.set(false);
        let domains = Bg::run(domain::list()).await.map_err(|e| format!("{e:#}"));
        match res {
            Ok(()) => {
                self.render(domains);
                true
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.render(domains.and(Err(msg)));
                false
            }
        }
    }

    fn join_dialog(self: &Rc<Self>) {
        let name = adw::EntryRow::builder().title("Name").build();
        let url = adw::EntryRow::builder()
            .title("authentik URL")
            .input_purpose(gtk::InputPurpose::Url)
            .build();
        let token = adw::PasswordEntryRow::builder()
            .title("Enrollment token")
            .build();
        let list = widgets::boxed_list();
        list.append(&name);
        list.append(&url);
        list.append(&token);
        let error = widgets::text("", &["error", "caption"]);
        error.set_visible(false);

        let cancel = gtk::Button::with_label("Cancel");
        let join = gtk::Button::builder()
            .label("Join")
            .sensitive(false)
            .css_classes(["suggested-action"])
            .build();
        let header = adw::HeaderBar::builder()
            .show_start_title_buttons(false)
            .show_end_title_buttons(false)
            .build();
        header.pack_start(&cancel);
        header.pack_end(&join);
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        body.append(&list);
        body.append(&error);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&body));
        let dialog = adw::Dialog::builder()
            .title("Join domain")
            .content_width(440)
            .child(&view)
            .build();

        let validate = glib::clone!(
            #[weak]
            name,
            #[weak]
            url,
            #[weak]
            token,
            #[weak]
            join,
            move || {
                let ok = Self::valid_name(&name.text())
                    && url::Url::parse(&url.text())
                        .is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
                    && !token.text().is_empty();
                join.set_sensitive(ok);
            }
        );
        for e in [name.upcast_ref::<adw::EntryRow>(), &url, token.upcast_ref()] {
            let v = validate.clone();
            e.connect_changed(move |_| v());
        }
        cancel.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            move |_| {
                dialog.close();
            }
        ));
        join.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            dialog,
            #[weak]
            cancel,
            #[weak]
            error,
            move |join| {
                let (n, u, t) = (
                    name.text().trim().to_owned(),
                    url.text().trim().to_owned(),
                    token.text().to_string(),
                );
                dialog.set_can_close(false);
                cancel.set_sensitive(false);
                join.set_sensitive(false);
                join.set_label(WAITING_FOR_ADMIN);
                error.set_visible(false);
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    join,
                    async move {
                        this.busy.set(true);
                        let res = Bg::run(domain::join(n, u, t)).await;
                        this.busy.set(false);
                        dialog.set_can_close(true);
                        cancel.set_sensitive(true);
                        join.set_label("Join");
                        join.set_sensitive(true);
                        match res {
                            Ok(()) => {
                                dialog.close();
                                Rc::clone(&this).refresh();
                            }
                            Err(e) => {
                                error.set_label(&format!("{e:#}"));
                                error.set_visible(true);
                            }
                        }
                    }
                ));
            }
        ));
        dialog.present(Some(&self.window));
    }
}

#[expect(clippy::missing_trait_methods, reason = "no header bar buttons")]
impl PageView for Domains {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn refresh(self: Rc<Self>) {
        glib::spawn_future_local(async move {
            let domains = Bg::run(domain::list()).await.map_err(|e| format!("{e:#}"));
            self.render(domains);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(Domains::valid_name("ak"));
        assert!(Domains::valid_name("ak-prod2"));
        assert!(!Domains::valid_name("-ak"));
        assert!(!Domains::valid_name(""));
        assert!(!Domains::valid_name("a.b"));
    }
}
