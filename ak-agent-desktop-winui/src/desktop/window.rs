//! The main window: navigation, the account chip and banners around the current page.

use std::time::Duration;

use ak_agent::{
    ssh::status::{SshConfig, SshStatusResponse},
    ui::{
        Page, Tone,
        profile::{Avatar, ProfileSummary},
        settings::Editor,
    },
};
use ak_platform::version::Versions;
use windows_reactor::{
    Border, Button, ButtonStyle, Callback, ColorScheme, Component, ComponentContext,
    ComponentTimer, ContentDialogExt as _, CornerRadius, EncodedImage, FontWeight, Grid,
    GridLength, HorizontalAlignment, Icon, Image, InfoBar, InfoBarSeverity, NavigationView,
    NavigationViewBackButtonVisible, NavigationViewItem, NavigationViewPaneDisplayMode, Stretch,
    SystemBackdrop, TextBlock, TextTrimming, Thickness, TitleBar, TooltipExt as _,
    VerticalAlignment, View, ViewContext, WindowConstraints, WindowTitleBarHeight, WindowVisuals,
    keyed,
};

use crate::desktop::{
    app::Shared,
    pages::{
        authorizations::{self, AuthzMsg},
        diagnostics::{self, DiagMsg},
        domains::{self, DomainMsg},
        mcp::McpMsg,
        profiles::{self, ProfileMsg},
        settings::{self, SettingsMsg},
    },
    platform::{self, APP_NAME},
    style::{self, Theme, glyph},
};

/// How often the visible state is checked for changes made outside the app.
const TICK: Duration = Duration::from_secs(5);

#[derive(Clone, PartialEq)]
pub(crate) struct WindowInput {
    pub(crate) shared: Shared,
    pub(crate) page: Page,
    pub(crate) navigate: (u64, Option<Page>),
    pub(crate) reload: u64,
    pub(crate) on_page: Callback<Page>,
    pub(crate) on_reload: Callback<()>,
    pub(crate) icon: String,
}

/// Everything the shell loads at once on open and on reload.
#[derive(Clone)]
pub(crate) struct ShellData {
    profiles: Vec<ProfileSummary>,
    active: String,
    settings: Editor,
    versions: Versions,
    ssh_status: Option<SshStatusResponse>,
    ssh_config: Option<SshConfig>,
}

#[derive(Clone)]
pub(crate) enum Msg {
    Nav(Option<Page>),
    Scheme(ColorScheme),
    Loaded(Box<ShellData>),
    Avatar(Option<Avatar>),
    Tick,
    SshStatus(Option<SshStatusResponse>),
    Copy(String, String),
    CopyReset,
    OpenUrl(String),
    Authz(AuthzMsg),
    Profile(ProfileMsg),
    Mcp(McpMsg),
    Domain(DomainMsg),
    Settings(SettingsMsg),
    Diag(DiagMsg),
}

pub(crate) struct MainWindow {
    pub(crate) shared: Shared,
    pub(crate) theme: Theme,
    pub(crate) page: Page,
    navigate: u64,
    reload: u64,
    pub(crate) profiles: Option<Vec<ProfileSummary>>,
    pub(crate) active: String,
    avatar: Option<Avatar>,
    pub(crate) settings: Option<Editor>,
    versions: Option<Versions>,
    pub(crate) ssh_status: Option<SshStatusResponse>,
    pub(crate) ssh_config: Option<SshConfig>,
    /// Key of the code block just copied, which shows a checkmark for a moment.
    pub(crate) copied: Option<String>,
    copied_timer: Option<ComponentTimer>,
    tick: Option<ComponentTimer>,
    pub(crate) authz: authorizations::State,
    pub(crate) profile: profiles::State,
    pub(crate) mcp_client: usize,
    pub(crate) domains: domains::State,
    pub(crate) settings_page: settings::State,
    pub(crate) diag: diagnostics::State,
}

impl MainWindow {
    /// Runs `work` on the agent's runtime and delivers its message to this window.
    pub(crate) fn spawn<F>(&self, ctx: &ComponentContext<Self>, work: F)
    where
        F: Future<Output = Msg> + Send + 'static,
    {
        let done = ctx.completion();
        self.shared.rt.spawn(async move {
            _ = done.complete(work.await);
        });
    }

    pub(crate) fn active_profile(&self) -> Option<&ProfileSummary> {
        self.profiles
            .as_ref()?
            .iter()
            .find(|p| p.name == self.active)
    }

    fn debug(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|s| s.toggle(&ak_agent::ui::settings::DEBUG))
    }

    fn load(&self, ctx: &ComponentContext<Self>) {
        let agent = self.shared.agent.clone();
        self.spawn(ctx, async move {
            let profiles = ProfileSummary::from_views(agent.profile_views().await);
            let active = agent.cfg.read().await.active_profile.clone();
            let settings = Editor::new(&agent.settings_view().await);
            let ssh_status = ak_agent::ssh::status::status(&agent).await.ok();
            let ssh_config = ak_agent::ssh::status::config(&agent).await.ok();
            let versions = {
                let update_check = agent
                    .settings()
                    .await
                    .telemetry
                    .update_check
                    .unwrap_or(true);
                ak_platform::version::versions(update_check).await
            };
            Msg::Loaded(Box::new(ShellData {
                profiles,
                active,
                settings,
                versions,
                ssh_status,
                ssh_config,
            }))
        });
    }

    /// Reloads what the shell shows, after the user changed something.
    pub(crate) fn reload(&self, ctx: &ComponentContext<Self>) {
        self.load(ctx);
    }

    fn navigate(&mut self, page: Page, input: &WindowInput, ctx: &ComponentContext<Self>) {
        if page == self.page {
            return;
        }
        self.page = page;
        input.on_page.call(page);
        self.enter_page(ctx);
    }

    /// Pages load their data when shown, like the web components did when attached.
    fn enter_page(&mut self, ctx: &ComponentContext<Self>) {
        match self.page {
            Page::Authorizations => self.authz_refresh(ctx),
            Page::Domains => self.domains_refresh(ctx),
            Page::Diagnostics => self.diag_refresh(ctx),
            Page::Settings => self.settings_page.drafts_reset(),
            Page::Profiles | Page::Ssh | Page::Mcp => {}
        }
    }

    fn user_chip(&self) -> View {
        let Some(p) = self.active_profile() else {
            return TextBlock::new().text("").into();
        };
        let status = p.header_status();
        let status_view = if status.tone == Tone::Danger {
            self.theme.badge(&status)
        } else {
            self.theme
                .badge(&ak_agent::ui::Badge::new(status.label, Tone::Muted))
        };
        let mut children: Vec<View> = vec![
            TextBlock::new()
                .text(p.account())
                .font_size(12.0)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            status_view,
        ];
        children.push(avatar(
            self.theme,
            self.avatar.as_ref().or(p.avatar.as_ref()),
            24.0,
        ));
        style::row(8.0, children)
            .vertical_alignment(VerticalAlignment::Center)
            .margin(Thickness::new(0.0, 0.0, 8.0, 0.0))
            .tooltip(format!("Profile {}", p.name))
    }

    fn status_bar(&self, ctx: &ViewContext<Self>) -> View {
        let v = self.versions.as_ref();
        let entry = |label: &str, value: View| -> View {
            style::row(
                4.0,
                vec![
                    TextBlock::new()
                        .text(format!("{label}:"))
                        .font_size(12.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .foreground(self.theme.muted())
                        .into(),
                    value,
                ],
            )
            .into()
        };
        let muted = |s: String| -> View { self.theme.caption(s).into() };
        let sysd = match v.map(|v| &v.sysd) {
            None => muted("—".into()),
            Some(s) => match &s.error {
                Some(e) => TextBlock::new()
                    .text("disconnected")
                    .font_size(12.0)
                    .foreground(self.theme.tone(Tone::Danger))
                    .tooltip(e),
                None => muted(format!("v{}", s.version.as_deref().unwrap_or("?"))),
            },
        };
        let mut children = vec![
            entry(
                "Desktop",
                muted(format!("v{}", v.map_or("—", |v| v.agent.as_str()))),
            ),
            entry("System", sysd),
        ];
        if let Some(update) = v.and_then(|v| v.update.as_ref()) {
            children.push(
                windows_reactor::HyperlinkButton::new()
                    .content(format!("Update available: v{}", update.version))
                    .on_click(ctx.message(Msg::OpenUrl(update.changelog_url.clone())))
                    .into(),
            );
        }
        style::column(2.0, children)
            .margin(Thickness::new(16.0, 8.0, 16.0, 12.0))
            .into()
    }

    fn navigation(&self, ctx: &ViewContext<Self>, content: View) -> View {
        let icons = |p: Page| match p {
            Page::Authorizations => glyph::SHIELD,
            Page::Profiles => glyph::CONTACT,
            Page::Ssh => glyph::KEY,
            Page::Mcp => glyph::ROBOT,
            Page::Domains => glyph::ORG,
            Page::Settings => glyph::SETTINGS,
            Page::Diagnostics => glyph::BUG,
        };
        let items: Vec<_> = Page::navigation(self.debug())
            .into_iter()
            .map(|p| {
                let label: View = match (p, &self.ssh_status) {
                    (Page::Ssh, Some(s)) => Grid::new()
                        .columns([GridLength::STAR, GridLength::Auto])
                        .column_spacing(8.0)
                        .children((
                            TextBlock::new().text(p.label()),
                            Border::new()
                                .grid_column(1)
                                .margin(Thickness::new(0.0, 0.0, 8.0, 0.0))
                                .content(
                                    self.theme.badge(&ak_agent::ui::ssh::status_badge(s.status)),
                                ),
                        ))
                        .into(),
                    _ => TextBlock::new().text(p.label()).into(),
                };
                keyed(
                    p.tag(),
                    NavigationViewItem::new()
                        .tag(p.tag())
                        .automation_name(p.label())
                        .icon(Icon::font(icons(p)))
                        .is_selected(p == self.page)
                        .content(label),
                )
            })
            .collect();
        NavigationView::new()
            .pane_display_mode(NavigationViewPaneDisplayMode::Left)
            .is_back_button_visible(NavigationViewBackButtonVisible::Collapsed)
            .is_pane_toggle_button_visible(false)
            .is_settings_visible(false)
            .always_show_header(false)
            .open_pane_length(232.0)
            .keyed_menu_items(items)
            .pane_footer(self.status_bar(ctx))
            .on_selected_tag_changed(ctx.callback(|tag: Option<std::rc::Rc<str>>| {
                Msg::Nav(tag.and_then(|t| Page::from_tag(&t)))
            }))
            // Retire the old page's controls when switching, so no state leaks between pages.
            .content(Grid::new().keyed_children([keyed(self.page.tag(), content)]))
            .into()
    }

    fn banners(&self, ctx: &ViewContext<Self>) -> Vec<View> {
        let mut banners: Vec<View> = Vec::new();
        if cfg!(debug_assertions) {
            banners.push(
                InfoBar::new()
                    .severity(InfoBarSeverity::Warning)
                    .title("Development build")
                    .message("Some features might not work.")
                    .is_open(true)
                    .is_closable(false)
                    .into(),
            );
        }
        for p in self.profiles.iter().flatten().filter(|p| p.needs_reauth()) {
            banners.push(
                Grid::new()
                    .children((
                        InfoBar::new()
                            .severity(InfoBarSeverity::Error)
                            .title("Session expired")
                            .message(format!(
                                "Your session for profile \"{}\" has expired.",
                                p.name
                            ))
                            .is_open(true)
                            .is_closable(false),
                        Button::new()
                            .style(ButtonStyle::Accent)
                            .horizontal_alignment(HorizontalAlignment::Right)
                            .vertical_alignment(VerticalAlignment::Center)
                            .margin(Thickness::new(0.0, 0.0, 12.0, 0.0))
                            .on_click(ctx.message(Msg::Profile(ProfileMsg::Reauth(p.name.clone()))))
                            .content("Sign in again"),
                    ))
                    .into(),
            );
        }
        banners
    }
}

/// A round avatar, or an empty circle without one.
pub(crate) fn avatar(theme: Theme, avatar: Option<&Avatar>, size: f64) -> View {
    let image = avatar.and_then(|a| {
        let image = Image::new()
            .width(size)
            .height(size)
            .stretch(Stretch::UniformToFill);
        match a {
            Avatar::Url(url) => image.source(url.as_str()).ok(),
            Avatar::Data { bytes, .. } if a.is_svg() => {
                Some(image.source_svg(EncodedImage::new(bytes.clone())))
            }
            Avatar::Data { bytes, .. } => Some(image.source_data(EncodedImage::new(bytes.clone()))),
        }
    });
    let border = Border::new()
        .width(size)
        .height(size)
        .corner_radius(CornerRadius::uniform(size / 2.0))
        .background(theme.subtle());
    match image {
        Some(image) => border.content(image).into(),
        None => border.into(),
    }
}

impl Component for MainWindow {
    type Input = WindowInput;
    type Message = Msg;

    fn create(input: &WindowInput, context: &ComponentContext<Self>) -> Self {
        let ctx = context;
        let mut window = Self {
            shared: input.shared.clone(),
            theme: Theme::default(),
            page: input.navigate.1.unwrap_or(input.page),
            navigate: input.navigate.0,
            reload: input.reload,
            profiles: None,
            active: String::new(),
            avatar: None,
            settings: None,
            versions: None,
            ssh_status: None,
            ssh_config: None,
            copied: None,
            copied_timer: None,
            tick: Some(ctx.set_timeout(TICK, Msg::Tick)),
            authz: authorizations::State::default(),
            profile: profiles::State::default(),
            mcp_client: 0,
            domains: domains::State::default(),
            settings_page: settings::State::default(),
            diag: diagnostics::State::default(),
        };
        window.load(ctx);
        window.enter_page(ctx);
        window
    }

    fn input_changed(&mut self, input: &WindowInput, ctx: &ComponentContext<Self>) {
        if input.navigate.0 != self.navigate {
            self.navigate = input.navigate.0;
            if let Some(page) = input.navigate.1 {
                self.navigate(page, input, ctx);
            }
        }
        if input.reload != self.reload {
            self.reload = input.reload;
            self.load(ctx);
        }
    }

    fn update(&mut self, message: Msg, ctx: &ComponentContext<Self>) {
        match message {
            Msg::Nav(Some(page)) => self.navigate(page, ctx.input(), ctx),
            Msg::Nav(None) => {}
            Msg::Scheme(scheme) => self.theme.dark = scheme == ColorScheme::Dark,
            Msg::Loaded(data) => {
                let data = *data;
                let active_changed = data.active != self.active;
                self.profiles = Some(data.profiles);
                self.active = data.active;
                self.settings_page.loaded();
                self.settings = Some(data.settings);
                self.versions = Some(data.versions);
                self.ssh_status = data.ssh_status;
                self.ssh_config = data.ssh_config;
                if self.page == Page::Diagnostics && !self.debug() {
                    self.page = Page::Settings;
                }
                if active_changed {
                    self.avatar = None;
                }
                if let Some(name) = self.active_profile().map(|p| p.name.clone()) {
                    let agent = self.shared.agent.clone();
                    self.spawn(ctx, async move {
                        match agent.user_info(&name).await {
                            Ok(u) => Msg::Avatar(Avatar::parse(&u.user.avatar)),
                            Err(e) => {
                                tracing::warn!("failed to fetch user info: {e:?}");
                                Msg::Avatar(None)
                            }
                        }
                    });
                }
            }
            Msg::Avatar(avatar) => self.avatar = avatar,
            Msg::Tick => {
                self.tick = Some(ctx.set_timeout(TICK, Msg::Tick));
                // ~/.ssh/config is usually edited elsewhere, so it's checked again regularly.
                let agent = self.shared.agent.clone();
                self.spawn(ctx, async move {
                    Msg::SshStatus(ak_agent::ssh::status::status(&agent).await.ok())
                });
                if self.page == Page::Authorizations {
                    self.authz_refresh(ctx);
                }
            }
            Msg::SshStatus(status) => self.ssh_status = status,
            Msg::Copy(key, text) => {
                if let Err(e) = platform::copy_text(&text) {
                    tracing::warn!("failed to copy: {e:?}");
                    return;
                }
                self.copied = Some(key);
                self.copied_timer =
                    Some(ctx.set_timeout(Duration::from_millis(1500), Msg::CopyReset));
            }
            Msg::CopyReset => self.copied = None,
            Msg::OpenUrl(url) => platform::open_url(&url),
            Msg::Authz(m) => self.authz_update(m, ctx),
            Msg::Profile(m) => self.profile_update(m, ctx),
            Msg::Mcp(McpMsg::Select(i)) => self.mcp_client = i,
            Msg::Domain(m) => self.domain_update(m, ctx),
            Msg::Settings(m) => self.settings_update(m, ctx),
            Msg::Diag(m) => self.diag_update(m, ctx),
        }
    }

    fn view(&self, input: &WindowInput, context: &mut ViewContext<Self>) -> View {
        let ctx = context;
        ctx.window_title(APP_NAME);
        ctx.window_visuals(
            WindowVisuals::new()
                .client_size(1376.0, 850.0)
                .constraints(WindowConstraints {
                    min_width: Some(960.0_f64),
                    min_height: Some(600.0_f64),
                    ..Default::default()
                })
                .backdrop(SystemBackdrop::Mica)
                .icon(input.icon.as_str()),
        );
        ctx.on_color_scheme(ctx.callback(Msg::Scheme));

        let page = match self.page {
            Page::Authorizations => self.authorizations_view(ctx),
            Page::Profiles => self.profiles_view(ctx),
            Page::Ssh => self.ssh_view(ctx),
            Page::Mcp => self.mcp_view(ctx),
            Page::Domains => self.domains_view(ctx),
            Page::Settings => self.settings_view(ctx),
            Page::Diagnostics => self.diag_view(ctx),
        };
        let title_bar = TitleBar::new()
            .preferred_height(WindowTitleBarHeight::Tall)
            .icon(Icon::image_file(&input.icon).unwrap_or_else(|_| Icon::font(glyph::SHIELD)))
            .title(APP_NAME)
            .right_header(self.user_chip());
        let banners = self.banners(ctx);
        let banner_rows = banners.len();
        let mut rows = vec![GridLength::Auto];
        rows.extend(std::iter::repeat_n(GridLength::Auto, banner_rows));
        rows.push(GridLength::STAR);
        let mut children: Vec<View> = vec![title_bar.into()];
        for (i, b) in banners.into_iter().enumerate() {
            children.push(
                Border::new()
                    .grid_row(i32::try_from(i + 1).unwrap_or_default())
                    .margin(Thickness::new(12.0, 0.0, 12.0, 8.0))
                    .content(b)
                    .into(),
            );
        }
        children.push(
            Border::new()
                .grid_row(i32::try_from(banner_rows + 1).unwrap_or_default())
                .content(self.navigation(ctx, page))
                .into(),
        );
        let root: View = Grid::new().rows(rows).children(children).into();
        // An element holds one dialog, so each wraps the root in its own border.
        let (setup, delete) = self.profile_dialogs(ctx);
        let (join, leave) = self.domain_dialogs(ctx);
        [setup, delete, join, leave]
            .into_iter()
            .fold(root, |inner, dialog| {
                Border::new().content(inner).content_dialog(dialog)
            })
    }
}

/// Text that's cut off with an ellipsis instead of wrapping.
pub(crate) fn ellipsis(text: impl Into<String>) -> TextBlock {
    TextBlock::new()
        .text(text.into())
        .text_trimming(TextTrimming::CharacterEllipsis)
}
