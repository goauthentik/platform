//! The device's profiles: switching, signing in again and deleting.

use std::rc::Rc;

use adw::prelude::*;
use ak_agent::ui::{
    Badge, Tone,
    profile::{ProfileSummary, format_date_time},
};
use gtk::{gio, glib};

use super::{PageView, header_button};
use crate::{
    ctx::{AppEvent, Ctx},
    profile_setup::ProfileSetup,
    rt::Bg,
    widgets::{self, PageFrame},
};

pub(crate) struct Profiles {
    ctx: Rc<Ctx>,
    window: adw::ApplicationWindow,
    frame: PageFrame,
    add: gtk::Button,
}

impl Profiles {
    pub(crate) fn new(ctx: &Rc<Ctx>, window: &adw::ApplicationWindow) -> Rc<Self> {
        let this = Rc::new(Self {
            ctx: Rc::clone(ctx),
            window: window.clone(),
            frame: PageFrame::new(
                "Each profile connects this device to one authentik account. Apps use the active \
                 profile.",
            ),
            add: header_button("Add profile"),
        });
        this.add.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| this.setup(None)
        ));
        this
    }

    fn setup(&self, reauth: Option<String>) {
        ProfileSetup::present(&self.ctx, &self.window, reauth);
    }

    fn toast(&self, message: &str) {
        let dialog = adw::AlertDialog::new(Some("Something went wrong"), Some(message));
        dialog.add_response("close", "Close");
        dialog.present(Some(&self.window));
    }

    fn render(self: &Rc<Self>) {
        self.frame.clear();
        let shell = self.ctx.shell.borrow();
        if shell.profiles.is_empty() {
            let add = widgets::pill("Add profile");
            add.connect_clicked(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |_| this.setup(None)
            ));
            self.frame.add(&widgets::status_page(
                "ak-user-symbolic",
                "No profiles",
                "Add a profile to connect this device to your authentik account.",
                Some(add.upcast_ref()),
            ));
            return;
        }
        for p in &shell.profiles {
            self.frame.add(&self.profile(p, p.name == shell.active));
        }
    }

    fn profile(self: &Rc<Self>, p: &ProfileSummary, active: bool) -> gtk::ListBox {
        let list = widgets::boxed_list();

        let avatar = adw::Avatar::new(52, Some(&p.username), true);
        if let Some(image) = p.avatar.clone() {
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = this)]
                self,
                #[weak]
                avatar,
                async move {
                    let texture = this.ctx.avatar(&image).await;
                    avatar.set_custom_image(texture.as_ref());
                }
            ));
        }

        let title = gtk::Box::builder().spacing(8).build();
        title.append(&widgets::text(&p.name, &["title-3"]));
        if active {
            title.append(&widgets::tone_badge("Active", Tone::Primary));
        }
        let mut badges = vec![(p.status_badge(), String::new())];
        if p.dpop_bound {
            badges.push((
                Badge::new("Key-bound", Tone::Primary),
                "Tokens are bound to a key on this device (DPoP)".to_owned(),
            ));
        }
        let who = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        who.append(&title);
        who.append(&widgets::text(&p.account(), &["dim-label"]));
        who.append(&widgets::badges(&badges));

        let head = gtk::Box::builder()
            .spacing(16)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        head.append(&avatar);
        head.append(&who);
        if !active {
            let activate = gtk::Button::builder()
                .label("Activate")
                .valign(gtk::Align::Center)
                .build();
            let name = p.name.clone();
            activate.connect_clicked(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |_| this.activate(name.clone())
            ));
            head.append(&activate);
        }
        head.append(&self.menu(p));
        list.append(
            &gtk::ListBoxRow::builder()
                .child(&head)
                .activatable(false)
                .build(),
        );

        list.append(&widgets::property("Server", &p.authentik_url));
        list.append(&widgets::property("Session key", p.session_key()));
        list.append(&widgets::property(
            "Last renewed",
            &format_date_time(p.last_renewed),
        ));
        list.append(&widgets::property(
            "Next renewal",
            &format_date_time(p.next_renew),
        ));
        list
    }

    /// Actions menu: sign in again, open authentik, delete.
    fn menu(self: &Rc<Self>, p: &ProfileSummary) -> gtk::MenuButton {
        let name = p.name.clone();
        let url = p.authentik_url.clone();
        let group = gio::SimpleActionGroup::new();
        let reauth = gio::SimpleAction::new("reauth", None);
        reauth.connect_activate(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[strong]
            name,
            move |_, _| this.setup(Some(name.clone()))
        ));
        let open = gio::SimpleAction::new("open", None);
        open.connect_activate(move |_, _| widgets::open_uri(&url));
        let delete = gio::SimpleAction::new("delete", None);
        delete.connect_activate(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, _| this.confirm_delete(name.clone())
        ));
        group.add_action(&reauth);
        group.add_action(&open);
        group.add_action(&delete);

        let model = gio::Menu::new();
        model.append(Some("Sign in again"), Some("profile.reauth"));
        model.append(Some("Open authentik"), Some("profile.open"));
        let danger = gio::Menu::new();
        danger.append(Some("Delete"), Some("profile.delete"));
        model.append_section(None, &danger);
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .menu_model(&model)
            .valign(gtk::Align::Center)
            .tooltip_text(format!("Actions for {}", p.name))
            .css_classes(["flat"])
            .build();
        button.insert_action_group("profile", Some(&group));
        button
    }

    fn activate(self: &Rc<Self>, name: String) {
        let agent = self.ctx.agent.clone();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                match Bg::run(async move { agent.switch_profile(&name).await }).await {
                    Ok(()) => this.ctx.send(AppEvent::Refresh),
                    Err(e) => this.toast(&format!("{e:#}")),
                }
            }
        ));
    }

    /// Asks first: deleting signs the device out of that account.
    fn confirm_delete(self: &Rc<Self>, name: String) {
        let dialog = adw::AlertDialog::new(
            Some(&format!("Delete profile “{name}”?")),
            Some("This device signs out of that account. Apps using the profile lose access."),
        );
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let window = self.window.clone();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                if dialog.choose_future(Some(&window)).await != "delete" {
                    return;
                }
                let agent = this.ctx.agent.clone();
                match Bg::run(async move { agent.delete_profile(&name).await }).await {
                    Ok(()) => this.ctx.send(AppEvent::Refresh),
                    Err(e) => this.toast(&format!("failed to delete profile: {e:#}")),
                }
            }
        ));
    }
}

impl PageView for Profiles {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn actions(&self) -> Option<gtk::Widget> {
        Some(self.add.clone().upcast())
    }

    fn refresh(self: Rc<Self>) {
        self.render();
    }
}
