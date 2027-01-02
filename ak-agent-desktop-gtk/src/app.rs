//! Application lifecycle: one instance per session, kept running in the tray.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

use adw::prelude::*;
use ak_agent::{
    Agent,
    ssh::txn::SshAccessDenied,
    token::{global::ProfilesReconciled, profile::ProfileReauthRequired},
    ui::{DeepLink, Page},
};
use gtk::{gio, glib};

use crate::{
    APP_ID, RESOURCE_PATH, WINDOW_TITLE,
    ctx::{AppEvent, Ctx},
    notify::Notifier,
    rt::Bg,
    tray::Tray,
    window::MainWindow,
};

pub(crate) struct App {
    app: adw::Application,
    ctx: Rc<Ctx>,
    window: RefCell<Option<Rc<MainWindow>>>,
    tray: Tray,
    /// Keeps running with no window open, like a tray app does.
    _hold: gio::ApplicationHoldGuard,
}

impl App {
    pub(crate) fn run() -> glib::ExitCode {
        let app = adw::Application::builder()
            .application_id(APP_ID)
            .flags(gio::ApplicationFlags::HANDLES_OPEN)
            .resource_base_path(RESOURCE_PATH)
            .build();
        // Only the primary instance gets `startup`; later launches are forwarded to it.
        let state: Rc<OnceCell<Rc<Self>>> = Rc::default();
        app.connect_startup(glib::clone!(
            #[strong]
            state,
            move |app| match Self::start(app) {
                Ok(s) => {
                    let _ = state.set(s);
                }
                Err(e) => {
                    tracing::error!("failed to start: {e:?}");
                    app.quit();
                }
            }
        ));
        // Set when ak-sysd starts the agent at login, where nobody asked for a window.
        let supervised = std::env::var_os("AK_AGENT_SUPERVISED").is_some();
        let stay_hidden = Cell::new(supervised);
        app.connect_activate(glib::clone!(
            #[strong]
            state,
            move |_| {
                if stay_hidden.take() {
                    return;
                }
                if let Some(s) = state.get() {
                    s.show(None);
                }
            }
        ));
        app.connect_open(glib::clone!(
            #[strong]
            state,
            move |_, files, _| {
                let Some(s) = state.get() else { return };
                for f in files {
                    match DeepLink::parse(&f.uri()) {
                        Some(DeepLink::Open { page }) => s.show(page),
                        None => s.show(None),
                    }
                }
            }
        ));
        // Activating the running instance would open its window.
        if supervised && app.register(None::<&gio::Cancellable>).is_ok() && app.is_remote() {
            return glib::ExitCode::SUCCESS;
        }
        app.run()
    }

    fn start(app: &adw::Application) -> eyre::Result<Rc<Self>> {
        let agent = Bg::handle().block_on(Agent::new())?;
        let (tx, rx) = async_channel::unbounded();
        Self::forward_agent_events(&agent, &tx);

        let ctx = Rc::new(Ctx::new(agent.clone(), tx.clone()));
        let tray = Tray::spawn(agent.clone(), tx);
        let this = Rc::new(Self {
            app: app.clone(),
            ctx,
            window: RefCell::default(),
            tray,
            _hold: app.hold(),
        });
        this.setup_actions();

        Bg::handle().spawn(async move {
            if let Err(e) = agent.start().await {
                tracing::error!("agent exited with error: {e}");
            }
        });
        Bg::handle().spawn(ak_platform::version::send_startup_analytics(None));

        glib::spawn_future_local(glib::clone!(
            #[weak]
            this,
            async move {
                while let Ok(e) = rx.recv().await {
                    this.handle(e);
                }
            }
        ));
        Ok(this)
    }

    /// The agent's events arrive on tokio; hand them to the main loop.
    fn forward_agent_events(agent: &Agent, tx: &async_channel::Sender<AppEvent>) {
        let send = |tx: &async_channel::Sender<AppEvent>, e| {
            if let Err(e) = tx.try_send(e) {
                tracing::warn!("failed to queue app event: {e}");
            }
        };
        let t = tx.clone();
        // Reconciled, not config reload: the UI must not refresh before new profiles'
        // managers exist.
        agent.bus.on(move |_: ProfilesReconciled| {
            send(&t, AppEvent::Refresh);
            async {}
        });
        let t = tx.clone();
        agent.bus.on(move |e: ProfileReauthRequired| {
            let (title, body) = e.notification();
            send(
                &t,
                AppEvent::Notify {
                    title: title.to_owned(),
                    body,
                },
            );
            // Shows the reauth banner if the window is open.
            send(&t, AppEvent::Refresh);
            async {}
        });
        let t = tx.clone();
        agent.bus.on(move |e: SshAccessDenied| {
            let (title, body) = e.notification();
            send(
                &t,
                AppEvent::Notify {
                    title: title.to_owned(),
                    body,
                },
            );
            async {}
        });
    }

    fn setup_actions(self: &Rc<Self>) {
        let quit = gio::ActionEntry::builder("quit")
            .activate(|app: &adw::Application, _, _| app.quit())
            .build();
        let about = gio::ActionEntry::builder("about")
            .activate(|app: &adw::Application, _, _| {
                let dialog = adw::AboutDialog::builder()
                    .application_name(WINDOW_TITLE)
                    .application_icon("authentik-agent-desktop")
                    .developer_name("Authentik Security Inc.")
                    .version(ak_meta::full_version())
                    .website("https://goauthentik.io")
                    .license_type(gtk::License::MitX11)
                    .build();
                dialog.present(app.active_window().as_ref());
            })
            .build();
        self.app.add_action_entries([quit, about]);
        self.app.set_accels_for_action("app.quit", &["<Ctrl>q"]);
        // Closing hides to the tray, see MainWindow.
        self.app.set_accels_for_action("window.close", &["<Ctrl>w"]);
    }

    fn handle(self: &Rc<Self>, e: AppEvent) {
        match e {
            AppEvent::Show(page) => self.show(page),
            AppEvent::Quit => self.app.quit(),
            AppEvent::Refresh => {
                if let Some(w) = self.window.borrow().as_ref()
                    && w.is_visible()
                {
                    w.refresh();
                }
                self.tray.refresh();
            }
            AppEvent::Notify { title, body } => Notifier::show(&title, &body),
        }
    }

    fn show(self: &Rc<Self>, page: Option<Page>) {
        let existing = self.window.borrow().clone();
        let window = existing.unwrap_or_else(|| {
            let w = MainWindow::new(&self.app, &self.ctx);
            *self.window.borrow_mut() = Some(Rc::clone(&w));
            w
        });
        window.present(page);
    }
}
