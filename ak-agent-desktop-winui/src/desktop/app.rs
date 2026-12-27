//! The application root: the tray icon and the main window, which closes to the tray.

use std::sync::Arc;

use ak_agent::{
    Agent,
    ssh::txn::SshAccessDenied,
    token::{global::ProfilesReconciled, profile::ProfileReauthRequired},
    ui::{DeepLink, Page},
};
use windows_reactor::{
    Application, ApplicationContext, ApplicationView, ApplicationViewContext, Callback, Key, Menu,
    MenuItem, NotifyIcon,
};

use crate::desktop::{
    bridge::Bridge,
    platform::{self, APP_NAME},
    window::{MainWindow, WindowInput},
};

const TRAY_OPEN: &str = "tray_open";
const TRAY_QUIT: &str = "tray_quit";
const TRAY_PROFILE: &str = "tray_profile:";

/// What the window and background work need: the agent, the runtime and the way back to the UI.
#[derive(Clone)]
pub(crate) struct Shared {
    pub(crate) agent: Agent,
    pub(crate) rt: tokio::runtime::Handle,
    pub(crate) bridge: Bridge<AppMessage>,
}

// The window only needs to know whether it still talks to the same agent.
#[expect(clippy::missing_trait_methods, reason = "`ne` is derived from `eq`")]
impl PartialEq for Shared {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.agent.cfg, &other.agent.cfg)
    }
}

pub(crate) struct AppInput {
    pub(crate) agent: Agent,
    pub(crate) rt: tokio::runtime::Handle,
    pub(crate) icon: String,
    /// Arguments the app was started with, which may hold a deep link.
    pub(crate) args: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) enum AppMessage {
    Show(Option<Page>),
    Args(Vec<String>),
    Tray(String),
    Profiles(Vec<String>, String),
    /// Profiles or their state changed; an open window reloads.
    Reload,
    PageChanged(Page),
}

pub(crate) struct AgentApp {
    shared: Shared,
    profiles: Vec<String>,
    active: String,
    page: Page,
    /// Bumped for each navigation request, so the window acts on repeats of the same page.
    navigate: u64,
    navigate_to: Option<Page>,
    reload: u64,
}

impl AgentApp {
    fn refresh_profiles(&self) {
        let shared = self.shared.clone();
        self.shared.rt.spawn(async move {
            let cfg = shared.agent.cfg.read().await;
            let mut names: Vec<_> = cfg.profiles.keys().cloned().collect();
            names.sort();
            let active = cfg.active_profile.clone();
            drop(cfg);
            shared.bridge.send(AppMessage::Profiles(names, active));
        });
    }

    fn handle_args(&mut self, args: &[String], context: &ApplicationContext<Self>) {
        // Deep links are routed; any other launch just shows the window.
        let links: Vec<_> = args.iter().filter_map(|a| DeepLink::parse(a)).collect();
        if links.is_empty() {
            self.show(None, context);
        }
        for DeepLink::Open { page } in links {
            self.show(page, context);
        }
    }

    fn show(&mut self, page: Option<Page>, context: &ApplicationContext<Self>) {
        if let Some(page) = page {
            self.page = page;
        }
        self.navigate += 1;
        self.navigate_to = page;
        context.show_window("main");
    }

    fn tray_menu(&self, context: &ApplicationViewContext<Self>) -> Menu {
        let mut items = vec![
            MenuItem::item(TRAY_OPEN, format!("Open {APP_NAME}")),
            MenuItem::separator("sep1"),
            MenuItem::disabled("tray_header", "Active profile"),
        ];
        if self.profiles.is_empty() {
            items.push(MenuItem::disabled(TRAY_PROFILE, "No profiles"));
        }
        for name in &self.profiles {
            // Reactor's menus have no check state; the mark stands in for it.
            let mark = if *name == self.active { "✓" } else { "    " };
            items.push(MenuItem::item(
                format!("{TRAY_PROFILE}{name}"),
                format!("{mark}  {}", name.replace('&', "&&")),
            ));
        }
        items.push(MenuItem::separator("sep2"));
        items.push(MenuItem::item(TRAY_QUIT, "Quit"));
        Menu::new(
            items,
            context
                .callback(|key: Key| AppMessage::Tray(key.as_str().unwrap_or_default().to_owned())),
        )
    }
}

impl Application for AgentApp {
    type Input = AppInput;
    type Message = AppMessage;

    fn create(input: &AppInput, context: &ApplicationContext<Self>) -> Self {
        let args_sender = context.sender();
        let bridge = Bridge::new(context.sender(), move |args| {
            _ = args_sender.send(AppMessage::Args(args));
        })
        .unwrap_or_else(|e| {
            #[expect(clippy::panic, reason = "the app can't run without its message window")]
            {
                panic!("failed to create the UI bridge: {e:?}")
            }
        });
        let shared = Shared {
            agent: input.agent.clone(),
            rt: input.rt.clone(),
            bridge: bridge.clone(),
        };
        let agent = &input.agent;

        // Reconciled, not config reload: the UI must not refresh before new profiles' managers
        // exist.
        let b = bridge.clone();
        agent.bus.on(move |_: ProfilesReconciled| {
            let b = b.clone();
            async move {
                b.send(AppMessage::Reload);
            }
        });
        let b = bridge;
        agent.bus.on(move |e: ProfileReauthRequired| {
            let (title, body) = e.notification();
            if let Err(e) = platform::notify(title, &body) {
                tracing::warn!("failed to show notification: {e:?}");
            }
            // Shows the reauth banner if the window is open.
            b.send(AppMessage::Reload);
            async {}
        });
        agent.bus.on(move |e: SshAccessDenied| {
            let (title, body) = e.notification();
            if let Err(e) = platform::notify(title, &body) {
                tracing::warn!("failed to show notification: {e:?}");
            }
            async {}
        });
        let a = agent.clone();
        input.rt.spawn(async move {
            if let Err(e) = a.start().await {
                tracing::error!("agent exited with error: {e}");
            }
        });
        input
            .rt
            .spawn(ak_platform::version::send_startup_analytics(None));

        let mut app = Self {
            shared,
            profiles: Vec::new(),
            active: String::new(),
            page: Page::Authorizations,
            navigate: 0,
            navigate_to: None,
            reload: 0,
        };
        app.refresh_profiles();
        // Like the Tauri app, a plain start stays in the tray; a deep link opens the window.
        let links: Vec<_> = input
            .args
            .iter()
            .filter_map(|a| DeepLink::parse(a))
            .collect();
        for DeepLink::Open { page } in links {
            app.show(page, context);
        }
        app
    }

    fn update(&mut self, message: AppMessage, context: &ApplicationContext<Self>) {
        match message {
            AppMessage::Show(page) => self.show(page, context),
            AppMessage::Args(args) => self.handle_args(&args, context),
            AppMessage::Tray(key) if key == TRAY_OPEN => self.show(None, context),
            AppMessage::Tray(key) if key == TRAY_QUIT => context.exit(),
            AppMessage::Tray(key) => {
                if let Some(name) = key.strip_prefix(TRAY_PROFILE)
                    && !name.is_empty()
                {
                    let shared = self.shared.clone();
                    let name = name.to_owned();
                    self.shared.rt.spawn(async move {
                        if let Err(e) = shared.agent.switch_profile(&name).await {
                            tracing::warn!("failed to switch profile: {e:?}");
                        }
                        shared.bridge.send(AppMessage::Reload);
                    });
                }
            }
            AppMessage::Profiles(names, active) => {
                self.profiles = names;
                self.active = active;
            }
            AppMessage::Reload => {
                self.reload += 1;
                self.refresh_profiles();
            }
            AppMessage::PageChanged(page) => self.page = page,
        }
    }

    fn view(&self, input: &AppInput, context: &ApplicationViewContext<Self>) -> ApplicationView {
        let on_page: Callback<Page> = context.callback(AppMessage::PageChanged);
        let on_reload: Callback<()> = context.message(AppMessage::Reload);
        ApplicationView::new()
            .window::<MainWindow>(
                "main",
                WindowInput {
                    shared: self.shared.clone(),
                    page: self.page,
                    navigate: (self.navigate, self.navigate_to),
                    reload: self.reload,
                    on_page,
                    on_reload,
                    icon: input.icon.clone(),
                },
            )
            .notify_icon(
                "tray",
                NotifyIcon::new(input.icon.clone())
                    .tooltip(APP_NAME)
                    .on_activate(context.callback(|_| AppMessage::Show(None)))
                    .menu(self.tray_menu(context)),
            )
    }
}
