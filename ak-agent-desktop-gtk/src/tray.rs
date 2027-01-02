//! The tray icon, over `StatusNotifierItem` (GNOME shows it with the `AppIndicator` extension).

use std::sync::Arc;

use ak_agent::Agent;
use gtk::gdk_pixbuf;
use ksni::{
    Icon, MenuItem, TrayMethods as _,
    menu::{CheckmarkItem, StandardItem},
};
use tokio::sync::OnceCell;

use crate::{APP_ID, RESOURCE_PATH, WINDOW_TITLE, ctx::AppEvent, rt::Bg};

struct TrayIcon {
    agent: Agent,
    events: async_channel::Sender<AppEvent>,
    icon: Vec<Icon>,
    profiles: Vec<String>,
    active: String,
}

impl TrayIcon {
    fn send(&self, e: AppEvent) {
        if let Err(e) = self.events.try_send(e) {
            tracing::warn!("failed to queue app event: {e}");
        }
    }
}

#[expect(clippy::missing_trait_methods, reason = "defaults are fine")]
impl ksni::Tray for TrayIcon {
    fn id(&self) -> String {
        APP_ID.to_owned()
    }

    fn title(&self) -> String {
        WINDOW_TITLE.to_owned()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon.clone()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(AppEvent::Show(None));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: format!("Open {WINDOW_TITLE}"),
                activate: Box::new(|t: &mut Self| t.send(AppEvent::Show(None))),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Active profile".to_owned(),
                enabled: false,
                ..Default::default()
            }
            .into(),
        ];
        if self.profiles.is_empty() {
            items.push(
                StandardItem {
                    label: "No profiles".to_owned(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }
        for name in &self.profiles {
            let target = name.clone();
            items.push(
                CheckmarkItem {
                    // `_` marks a mnemonic in menu text.
                    label: name.replace('_', "__"),
                    checked: *name == self.active,
                    activate: Box::new(move |t: &mut Self| {
                        let agent = t.agent.clone();
                        let events = t.events.clone();
                        let name = target.clone();
                        tokio::spawn(async move {
                            if let Err(e) = agent.switch_profile(&name).await {
                                tracing::warn!("failed to switch profile: {e:?}");
                            }
                            // Clicking toggles the checkmark, even if the switch failed.
                            let _ = events.send(AppEvent::Refresh).await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit".to_owned(),
                activate: Box::new(|t: &mut Self| t.send(AppEvent::Quit)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub(crate) struct Tray {
    agent: Agent,
    handle: Arc<OnceCell<ksni::Handle<TrayIcon>>>,
}

impl Tray {
    pub(crate) fn spawn(agent: Agent, events: async_channel::Sender<AppEvent>) -> Self {
        let tray = Self {
            agent: agent.clone(),
            handle: Arc::default(),
        };
        let icon = TrayIcon {
            agent,
            events,
            icon: Self::icon(),
            profiles: Vec::new(),
            active: String::new(),
        };
        let cell = Arc::clone(&tray.handle);
        let agent = tray.agent.clone();
        Bg::handle().spawn(async move {
            // ak-sysd may start the agent before the desktop's tray; the icon shows up once it's
            // there.
            match icon.assume_sni_available(true).spawn().await {
                Ok(handle) => {
                    let _ = cell.set(handle);
                    Self::update(&agent, &cell).await;
                }
                Err(e) => tracing::warn!("failed to show tray icon: {e}"),
            }
        });
        tray
    }

    /// Updates the profiles in the menu.
    pub(crate) fn refresh(&self) {
        let agent = self.agent.clone();
        let cell = Arc::clone(&self.handle);
        Bg::handle().spawn(async move { Self::update(&agent, &cell).await });
    }

    async fn update(agent: &Agent, cell: &OnceCell<ksni::Handle<TrayIcon>>) {
        let Some(handle) = cell.get() else { return };
        let (mut profiles, active) = {
            let cfg = agent.cfg.read().await;
            (
                cfg.profiles.keys().cloned().collect::<Vec<_>>(),
                cfg.active_profile.clone(),
            )
        };
        profiles.sort();
        handle
            .update(|t| {
                t.profiles = profiles;
                t.active = active;
            })
            .await;
    }

    /// The colored tray icon as ARGB32: GNOME draws white symbolic icons on a dark panel,
    /// where it stands out.
    fn icon() -> Vec<Icon> {
        let Ok(pixbuf) = gdk_pixbuf::Pixbuf::from_resource(&format!("{RESOURCE_PATH}/tray.png"))
        else {
            return Vec::new();
        };
        // tray.png is RGBA.
        if !pixbuf.has_alpha() {
            return Vec::new();
        }
        let (w, h) = (pixbuf.width(), pixbuf.height());
        let stride = usize::try_from(pixbuf.rowstride()).unwrap_or_default();
        let bytes = pixbuf.read_pixel_bytes();
        let width = usize::try_from(w).unwrap_or_default();
        let mut data = Vec::with_capacity(width * usize::try_from(h).unwrap_or_default() * 4);
        for row in bytes.chunks(stride) {
            let Some(row) = row.get(..width * 4) else {
                break;
            };
            for &[r, g, b, a] in row.as_chunks::<4>().0 {
                data.extend_from_slice(&[a, r, g, b]);
            }
        }
        vec![Icon {
            width: w,
            height: h,
            data,
        }]
    }
}
