//! Requests by other processes to use the account.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use ak_agent::ui::{
    authz::{Details, Filter, Process, Row},
    profile::Avatar,
};
use ak_platform_authz::{AuthOutcome, AuthRecord};
use gtk::glib;

use super::{PageView, header_button};
use crate::{
    ctx::{Ctx, texture_from_bytes},
    profile_setup::ProfileSetup,
    widgets::{self, PageFrame},
};

pub(crate) struct Authorizations {
    ctx: Rc<Ctx>,
    window: adw::ApplicationWindow,
    frame: PageFrame,
    refresh: gtk::Button,
    filter: Cell<Filter>,
    records: RefCell<Vec<AuthRecord>>,
    list: gtk::Box,
}

impl Authorizations {
    pub(crate) fn new(ctx: &Rc<Ctx>, window: &adw::ApplicationWindow) -> Rc<Self> {
        let this = Rc::new(Self {
            ctx: Rc::clone(ctx),
            window: window.clone(),
            frame: PageFrame::new(
                "Requests by other processes to use your account since authentik Agent was \
                 started.",
            ),
            refresh: header_button("Refresh"),
            filter: Cell::new(Filter::All),
            records: RefCell::default(),
            list: gtk::Box::new(gtk::Orientation::Vertical, 0),
        });
        this.refresh.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| this.refresh()
        ));
        this
    }

    fn render(self: &Rc<Self>) {
        self.frame.clear();
        if self.ctx.shell.borrow().active_profile().is_none() {
            let add = widgets::pill("Add profile");
            add.connect_clicked(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |_| ProfileSetup::present(&this.ctx, &this.window, None)
            ));
            self.frame.add(&widgets::status_page(
                "ak-security-symbolic",
                "Connect to authentik",
                "Set up a profile to sign in to your authentik instance. Apps on this device can \
                 then request access to your account, and every request shows up here.",
                Some(add.upcast_ref()),
            ));
            return;
        }
        self.frame.add(&self.filters());
        self.frame.add(&self.list);
        self.render_list();
    }

    /// Linked toggle buttons, each with how many records it shows.
    fn filters(self: &Rc<Self>) -> gtk::Box {
        let records = self.records.borrow();
        let b = gtk::Box::builder()
            .css_classes(["linked"])
            .halign(gtk::Align::Start)
            .build();
        let mut group: Option<gtk::ToggleButton> = None;
        for f in Filter::ALL {
            let label = gtk::Box::builder().spacing(6).build();
            label.append(&gtk::Label::new(Some(f.label())));
            label.append(&widgets::text(
                &f.count(&records).to_string(),
                &["dim-label", "numeric"],
            ));
            let btn = gtk::ToggleButton::builder()
                .child(&label)
                .active(self.filter.get() == f)
                .build();
            btn.set_group(group.as_ref());
            btn.connect_toggled(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |b| {
                    if b.is_active() {
                        this.filter.set(f);
                        this.render_list();
                    }
                }
            ));
            group.get_or_insert_with(|| btn.clone());
            b.append(&btn);
        }
        b
    }

    fn render_list(&self) {
        widgets::clear(&self.list);
        let records = self.records.borrow();
        let shown: Vec<_> = records
            .iter()
            .filter(|r| self.filter.get().matches(r))
            .collect();
        if shown.is_empty() {
            self.list.append(&widgets::status_page(
                "ak-security-symbolic",
                "No authorizations yet",
                "When an app on this device asks to use your account, it shows up here.",
                None,
            ));
            return;
        }
        let show_profile = self.ctx.shell.borrow().profiles.len() > 1;
        let list = widgets::boxed_list();
        for r in shown {
            list.append(&Self::row(r, show_profile));
        }
        self.list.append(&list);
    }

    fn row(r: &AuthRecord, show_profile: bool) -> adw::ExpanderRow {
        let view = Row::new(r);
        let row = adw::ExpanderRow::builder()
            .title(glib::markup_escape_text(&view.name))
            .subtitle(format!(
                "{} · <tt>{}</tt>",
                glib::markup_escape_text(&view.action),
                glib::markup_escape_text(&view.target)
            ))
            .build();

        let (outcome, tone) = view.outcome;
        row.add_prefix(
            &gtk::Image::builder()
                .icon_name(match r.outcome {
                    AuthOutcome::Allowed => "ak-checkmark-symbolic",
                    AuthOutcome::Denied => "ak-close-symbolic",
                    AuthOutcome::Failed => "ak-warning-symbolic",
                })
                .tooltip_text(outcome)
                .css_classes([widgets::tone_class(tone)])
                .build(),
        );
        // App icons are always data URLs.
        let icon = match &view.icon {
            Some(Avatar::Data { bytes, .. }) => texture_from_bytes(bytes),
            _ => None,
        };
        if let Some(t) = icon {
            let img = gtk::Image::from_paintable(Some(&t));
            img.set_pixel_size(32);
            row.add_prefix(&img);
        } else {
            row.add_prefix(&adw::Avatar::new(32, Some(&view.name), true));
        }

        let suffix = gtk::Box::builder().spacing(12).build();
        if show_profile {
            suffix.append(
                &gtk::Label::builder()
                    .label(&view.profile)
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        let decision = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();
        if !view.badges.is_empty() {
            decision.append(&widgets::badges(&view.badges));
        }
        let decided = widgets::text(view.decision, &["dim-label", "caption"]);
        decision.append(&decided);
        suffix.append(&decision);
        let time = widgets::text(&view.time, &["dim-label", "caption", "numeric"]);
        time.set_tooltip_text(Some(&view.time_full));
        suffix.append(&time);
        // The row gives its suffix the least width it can take, which breaks words.
        for l in [&decided, &time] {
            l.set_wrap(false);
        }
        row.add_suffix(&suffix);

        row.add_row(&Self::details(&Details::new(r)));
        row
    }

    fn details(d: &Details) -> gtk::Box {
        let b = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(12)
            .margin_bottom(16)
            .margin_start(16)
            .margin_end(16)
            .build();
        if !d.request.is_empty() {
            let grid = gtk::Grid::builder()
                .column_spacing(16)
                .row_spacing(4)
                .build();
            for (i, (label, value)) in (0_i32..).zip(&d.request) {
                grid.attach(&widgets::text(label, &["dim-label"]), 0, i, 1, 1);
                let v = widgets::text(value, &["monospace"]);
                v.set_selectable(true);
                v.set_hexpand(true);
                grid.attach(&v, 1, i, 1, 1);
            }
            b.append(&grid);
        }
        if d.no_caller {
            b.append(&widgets::text(
                "No details about the caller.",
                &["dim-label", "caption"],
            ));
            return b;
        }
        if let Some(agent) = &d.ai_agent {
            b.append(&widgets::text(agent, &["dim-label"]));
        }
        for n in &d.notices {
            b.append(&widgets::text(n, &["warning"]));
        }
        if let Some(app) = &d.app {
            let l = widgets::text(app, &["dim-label", "caption", "monospace"]);
            l.set_selectable(true);
            b.append(&l);
        }
        let chain = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_start(4)
            .build();
        for p in &d.chain {
            chain.append(&Self::process(p));
        }
        let framed = gtk::Box::builder().spacing(12).build();
        framed.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        framed.append(&chain);
        b.append(&framed);
        b
    }

    fn process(p: &Process) -> gtk::Box {
        let b = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let head = gtk::Box::builder().spacing(8).build();
        head.append(&widgets::text(&p.name, &["heading"]));
        head.append(&widgets::text(&p.meta, &["dim-label", "caption"]));
        if let Some(signature) = &p.signature {
            head.append(&widgets::badges(std::slice::from_ref(signature)));
        }
        b.append(&head);
        if let Some(signer) = &p.signer {
            b.append(&widgets::text(signer, &["dim-label", "caption"]));
        }
        let cmd = widgets::text(&p.command, &["dim-label", "caption", "monospace"]);
        cmd.set_selectable(true);
        b.append(&cmd);
        b
    }
}

impl PageView for Authorizations {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn actions(&self) -> Option<gtk::Widget> {
        Some(self.refresh.clone().upcast())
    }

    fn refresh(self: Rc<Self>) {
        *self.records.borrow_mut() = ak_platform_authz::history();
        self.render();
    }
}
