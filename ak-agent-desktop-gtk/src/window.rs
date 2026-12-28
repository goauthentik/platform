//! The main window: a sidebar of pages next to the current page.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use adw::prelude::*;
use ak_agent::ui::{Page, Tone, ssh::status_badge};
use gtk::glib;

use crate::{
    WINDOW_TITLE,
    ctx::{Ctx, Shell},
    pages::{self, PageView},
    profile_setup::ProfileSetup,
    widgets,
};

/// Signed-in user at the bottom of the sidebar.
struct Account {
    root: gtk::Box,
    avatar: adw::Avatar,
    name: gtk::Label,
    status: gtk::Label,
}

pub(crate) struct MainWindow {
    win: adw::ApplicationWindow,
    ctx: Rc<Ctx>,
    split: adw::NavigationSplitView,
    nav: gtk::ListBox,
    ssh_badge: gtk::Label,
    content: adw::NavigationPage,
    actions: gtk::Stack,
    stack: gtk::Stack,
    banners: gtk::Box,
    account: Account,
    versions: gtk::Box,
    pages: RefCell<HashMap<Page, Rc<dyn PageView>>>,
    current: Cell<Page>,
}

impl MainWindow {
    pub(crate) fn new(app: &adw::Application, ctx: &Rc<Ctx>) -> Rc<Self> {
        let nav = gtk::ListBox::builder()
            .css_classes(["navigation-sidebar"])
            .build();
        let ssh_badge = widgets::tone_badge("", Tone::Muted);
        ssh_badge.set_visible(false);
        for page in Page::navigation(true) {
            nav.append(&Self::nav_row(page, &ssh_badge));
        }

        // The brand mark as an icon, so it's drawn crisply at any scale, next to a plain title.
        let logo = gtk::Box::builder().spacing(8).build();
        logo.append(
            &gtk::Image::builder()
                .icon_name("ak-logo")
                .pixel_size(24)
                .build(),
        );
        logo.append(
            &gtk::Label::builder()
                .label(WINDOW_TITLE)
                .css_classes(["heading"])
                .build(),
        );
        let menu = gtk::gio::Menu::new();
        menu.append(Some("About authentik Agent"), Some("app.about"));
        menu.append(Some("Quit"), Some("app.quit"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text("Main Menu")
            .build();
        let sidebar_header = adw::HeaderBar::builder()
            .title_widget(&logo)
            .show_end_title_buttons(false)
            .build();
        sidebar_header.pack_end(&menu_button);

        let account = Account::new();
        let versions = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_start(18)
            .margin_end(18)
            .margin_bottom(12)
            .build();
        let footer = gtk::Box::new(gtk::Orientation::Vertical, 6);
        footer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        footer.append(&account.root);
        footer.append(&versions);

        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&sidebar_header);
        sidebar_view.set_content(Some(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&nav)
                .build(),
        ));
        sidebar_view.add_bottom_bar(&footer);
        let sidebar = adw::NavigationPage::builder()
            .title(WINDOW_TITLE)
            .child(&sidebar_view)
            .build();

        let actions = gtk::Stack::builder().hhomogeneous(false).build();
        let header = adw::HeaderBar::new();
        header.pack_end(&actions);
        let banners = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if cfg!(debug_assertions) {
            banners.append(
                &adw::Banner::builder()
                    .title("Development build: some features might not work.")
                    .revealed(true)
                    .build(),
            );
        }
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        let content_view = adw::ToolbarView::new();
        content_view.add_top_bar(&header);
        content_view.add_top_bar(&banners);
        content_view.set_content(Some(&stack));
        let content = adw::NavigationPage::builder()
            .title(Page::Authorizations.label())
            .child(&content_view)
            .build();

        let split = adw::NavigationSplitView::builder()
            .sidebar(&sidebar)
            .content(&content)
            .min_sidebar_width(220.0)
            .max_sidebar_width(260.0)
            .build();
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title(WINDOW_TITLE)
            .default_width(1180)
            .default_height(780)
            .width_request(360)
            .height_request(400)
            .content(&split)
            .build();
        if cfg!(debug_assertions) {
            win.add_css_class("devel");
        }
        // Narrow windows show the sidebar and the page one at a time.
        if let Ok(cond) = adw::BreakpointCondition::parse("max-width: 640sp") {
            let bp = adw::Breakpoint::new(cond);
            bp.add_setter(&split, "collapsed", Some(&true.to_value()));
            win.add_breakpoint(bp);
        }

        let this = Rc::new(Self {
            win,
            ctx: Rc::clone(ctx),
            split,
            nav,
            ssh_badge,
            content,
            actions,
            stack,
            banners,
            account,
            versions,
            pages: RefCell::default(),
            current: Cell::new(Page::Authorizations),
        });
        this.connect();
        this
    }

    fn nav_row(page: Page, ssh_badge: &gtk::Label) -> gtk::ListBoxRow {
        let icon = match page {
            Page::Authorizations => "ak-security-symbolic",
            Page::Profiles => "ak-user-symbolic",
            Page::Ssh => "ak-key-symbolic",
            Page::Mcp => "ak-ai-agent-symbolic",
            Page::Domains => "ak-enterprise-symbolic",
            Page::Settings => "ak-settings-symbolic",
            Page::Diagnostics => "ak-debug-symbolic",
        };
        let b = gtk::Box::builder().spacing(12).build();
        b.append(&gtk::Image::from_icon_name(icon));
        b.append(
            &gtk::Label::builder()
                .label(page.label())
                .xalign(0.0)
                .hexpand(true)
                .build(),
        );
        if page == Page::Ssh {
            b.append(ssh_badge);
        }
        let row = gtk::ListBoxRow::builder()
            .child(&b)
            .name(page.tag())
            .build();
        row.update_property(&[gtk::accessible::Property::Label(page.label())]);
        row.set_visible(page != Page::Diagnostics);
        row
    }

    fn connect(self: &Rc<Self>) {
        self.nav.connect_row_selected(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, row| {
                let Some(id) = row.map(|r| r.widget_name()) else {
                    return;
                };
                // navigate() selects the row itself; don't loop.
                if let Some(p) = Page::from_tag(&id)
                    && p != this.current.get()
                {
                    this.navigate(p);
                }
                this.split.set_show_content(true);
            }
        ));
        // Closing keeps the agent running in the tray.
        self.win.connect_close_request(|win| {
            win.set_visible(false);
            glib::Propagation::Stop
        });
        // ~/.ssh/config is usually edited elsewhere, so re-check when the window regains focus.
        self.win.connect_is_active_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |w| {
                if w.is_active() {
                    this.refresh_on_focus();
                }
            }
        ));
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.win.is_visible()
    }

    pub(crate) fn present(self: &Rc<Self>, page: Option<Page>) {
        self.win.present();
        self.navigate(page.unwrap_or_else(|| self.current.get()));
        self.refresh();
    }

    fn page(self: &Rc<Self>, page: Page) -> Rc<dyn PageView> {
        if let Some(p) = self.pages.borrow().get(&page) {
            return Rc::clone(p);
        }
        let view = pages::build(page, &self.ctx, &self.win);
        self.stack.add_named(&view.root(), Some(page.tag()));
        self.actions.add_named(
            &view
                .actions()
                .unwrap_or_else(|| gtk::Box::default().upcast()),
            Some(page.tag()),
        );
        self.pages.borrow_mut().insert(page, Rc::clone(&view));
        view
    }

    fn navigate(self: &Rc<Self>, page: Page) {
        let view = self.page(page);
        self.current.set(page);
        self.stack.set_visible_child_name(page.tag());
        self.actions.set_visible_child_name(page.tag());
        self.content.set_title(page.label());
        let mut child = self.nav.first_child();
        while let Some(c) = child {
            if let Ok(row) = c.clone().downcast::<gtk::ListBoxRow>()
                && row.widget_name() == page.tag()
            {
                self.nav.select_row(Some(&row));
            }
            child = c.next_sibling();
        }
        view.refresh();
    }

    /// Fetches profiles, versions and status again, and redraws everything showing them.
    pub(crate) fn refresh(self: &Rc<Self>) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let shell = Shell::fetch(&this.ctx.agent).await;
                *this.ctx.shell.borrow_mut() = shell;
                this.update_chrome().await;
                if let Some(p) = this.pages.borrow().get(&this.current.get()).cloned() {
                    p.refresh();
                }
            }
        ));
    }

    fn refresh_on_focus(self: &Rc<Self>) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = this)]
            self,
            async move {
                let agent = this.ctx.agent.clone();
                let ssh =
                    crate::rt::Bg::run(
                        async move { ak_agent::ssh::status::status(&agent).await.ok() },
                    )
                    .await;
                this.ctx.shell.borrow_mut().ssh = ssh;
                this.update_ssh_badge();
                let current = this.current.get();
                if matches!(current, Page::Authorizations | Page::Ssh)
                    && let Some(p) = this.pages.borrow().get(&current).cloned()
                {
                    p.refresh();
                }
            }
        ));
    }

    fn update_ssh_badge(&self) {
        let shell = self.ctx.shell.borrow();
        match &shell.ssh {
            Some(s) => {
                let badge = status_badge(s.status);
                self.ssh_badge.set_label(&badge.label);
                for t in [Tone::Success, Tone::Warning, Tone::Danger, Tone::Muted] {
                    self.ssh_badge.remove_css_class(widgets::tone_class(t));
                }
                self.ssh_badge
                    .add_css_class(widgets::tone_class(badge.tone));
                self.ssh_badge.set_visible(true);
            }
            None => self.ssh_badge.set_visible(false),
        }
    }

    async fn update_chrome(self: &Rc<Self>) {
        self.update_ssh_badge();
        let debug = self.ctx.shell.borrow().debug;
        if let Some(row) = self.nav.last_child() {
            row.set_visible(debug);
        }
        if !debug && self.current.get() == Page::Diagnostics {
            self.navigate(Page::Settings);
        }
        self.update_banners();
        self.update_versions();
        self.update_account().await;
    }

    fn update_banners(self: &Rc<Self>) {
        let mut child = self.banners.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            if c.widget_name() == "reauth" {
                self.banners.remove(&c);
            }
        }
        let shell = self.ctx.shell.borrow();
        for profile in shell.profiles.iter().filter(|p| p.needs_reauth()) {
            let banner = adw::Banner::builder()
                .title(glib::markup_escape_text(&format!(
                    "Your session for profile \"{}\" has expired.",
                    profile.name
                )))
                .button_label("Sign in again")
                .revealed(true)
                .name("reauth")
                .build();
            let name = profile.name.clone();
            banner.connect_button_clicked(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |_| ProfileSetup::present(&this.ctx, &this.win, Some(name.clone()))
            ));
            self.banners.append(&banner);
        }
    }

    fn update_versions(&self) {
        widgets::clear(&self.versions);
        let shell = self.ctx.shell.borrow();
        let entry = |label: &str, value: &str| {
            widgets::markup(
                &format!(
                    "<b>{}:</b> {}",
                    glib::markup_escape_text(label),
                    glib::markup_escape_text(value)
                ),
                &["caption", "dim-label"],
            )
        };
        let v = shell.versions.as_ref();
        self.versions.append(&entry(
            "Desktop",
            &v.map_or_else(|| "—".to_owned(), |v| format!("v{}", v.agent)),
        ));
        match v.map(|v| &v.sysd) {
            Some(s) if s.error.is_some() => {
                let l = widgets::markup(
                    "<b>System:</b> <span foreground=\"red\">disconnected</span>",
                    &["caption", "dim-label"],
                );
                l.set_tooltip_text(s.error.as_deref());
                self.versions.append(&l);
            }
            Some(s) => self.versions.append(&entry(
                "System",
                &s.version
                    .as_ref()
                    .map_or_else(|| "—".to_owned(), |v| format!("v{v}")),
            )),
            None => self.versions.append(&entry("System", "—")),
        }
        if let Some(u) = v.and_then(|v| v.update.as_ref()) {
            let link = gtk::LinkButton::builder()
                .uri(&u.changelog_url)
                .label(format!("Update available: v{}", u.version))
                .halign(gtk::Align::Start)
                .css_classes(["caption"])
                .build();
            self.versions.append(&link);
        }
    }

    async fn update_account(&self) {
        let (profile, avatar) = {
            let shell = self.ctx.shell.borrow();
            (shell.active_profile().cloned(), shell.avatar.clone())
        };
        let Some(profile) = profile else {
            self.account.root.set_visible(false);
            return;
        };
        let status = profile.header_status();
        self.account.root.set_visible(true);
        self.account
            .root
            .set_tooltip_text(Some(&format!("Profile {}", profile.name)));
        self.account.avatar.set_text(Some(&profile.username));
        self.account.name.set_label(&profile.account());
        self.account.status.set_label(&status.label);
        for c in ["error", "dim-label"] {
            self.account.status.remove_css_class(c);
        }
        self.account
            .status
            .add_css_class(widgets::tone_class(status.tone));
        let texture = match avatar.or(profile.avatar) {
            Some(a) => self.ctx.avatar(&a).await,
            None => None,
        };
        self.account.avatar.set_custom_image(texture.as_ref());
    }
}

impl Account {
    fn new() -> Self {
        let avatar = adw::Avatar::new(32, None, true);
        let name = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption-heading"])
            .build();
        let status = widgets::tone_badge("", Tone::Muted);
        let text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();
        text.append(&name);
        text.append(&status);
        let root = gtk::Box::builder()
            .spacing(10)
            .margin_start(12)
            .margin_end(12)
            .margin_top(6)
            .build();
        root.append(&avatar);
        root.append(&text);
        root.set_visible(false);
        Self {
            root,
            avatar,
            name,
            status,
        }
    }
}
