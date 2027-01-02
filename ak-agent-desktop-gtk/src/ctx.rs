//! State shared by the window, its pages and the tray.

use std::{cell::RefCell, collections::HashMap};

use ak_agent::{
    Agent,
    ssh::status::SshStatusResponse,
    ui::{
        Page,
        profile::{Avatar, ProfileSummary},
    },
};
use ak_platform::version::Versions;
use gtk::{gdk, gio, glib};

use crate::rt::Bg;

/// Something for the app to do, from any thread.
pub(crate) enum AppEvent {
    /// Show the main window, optionally on a page.
    Show(Option<Page>),
    Quit,
    /// Profiles or settings changed: refresh the window and the tray.
    Refresh,
    Notify {
        title: String,
        body: String,
    },
}

/// What the window chrome shows, fetched together on every refresh.
#[derive(Default)]
pub(crate) struct Shell {
    pub(crate) profiles: Vec<ProfileSummary>,
    pub(crate) active: String,
    /// Avatar of the signed-in user of the active profile.
    pub(crate) avatar: Option<Avatar>,
    pub(crate) versions: Option<Versions>,
    pub(crate) ssh: Option<SshStatusResponse>,
    pub(crate) debug: bool,
}

impl Shell {
    pub(crate) fn active_profile(&self) -> Option<&ProfileSummary> {
        self.profiles.iter().find(|p| p.name == self.active)
    }

    pub(crate) async fn fetch(agent: &Agent) -> Self {
        let agent = agent.clone();
        Bg::run(async move {
            let profiles = ProfileSummary::from_views(agent.profile_views().await);
            let active = agent.cfg.read().await.active_profile.clone();
            let mut avatar = None;
            if profiles.iter().any(|p| p.name == active) {
                match agent.user_info(&active).await {
                    Ok(u) => avatar = Avatar::parse(&u.user.avatar),
                    Err(e) => tracing::warn!("failed to fetch user info: {e:?}"),
                }
            }
            let ssh = ak_agent::ssh::status::status(&agent)
                .await
                .inspect_err(|e| tracing::warn!("failed to fetch SSH status: {e:?}"))
                .ok();
            let settings = agent.settings().await;
            let debug = settings.debug.unwrap_or(false);
            let versions = Some(
                ak_platform::version::versions(settings.telemetry.update_check.unwrap_or(true))
                    .await,
            );
            Self {
                profiles,
                active,
                avatar,
                versions,
                ssh,
                debug,
            }
        })
        .await
    }
}

pub(crate) struct Ctx {
    pub(crate) agent: Agent,
    pub(crate) events: async_channel::Sender<AppEvent>,
    pub(crate) shell: RefCell<Shell>,
    avatars: RefCell<HashMap<String, Option<gdk::Texture>>>,
}

impl Ctx {
    pub(crate) fn new(agent: Agent, events: async_channel::Sender<AppEvent>) -> Self {
        Self {
            agent,
            events,
            shell: RefCell::default(),
            avatars: RefCell::default(),
        }
    }

    pub(crate) fn send(&self, e: AppEvent) {
        if let Err(e) = self.events.try_send(e) {
            tracing::warn!("failed to queue app event: {e}");
        }
    }

    pub(crate) async fn avatar(&self, avatar: &Avatar) -> Option<gdk::Texture> {
        let url = match avatar {
            Avatar::Data { bytes, .. } => return texture_from_bytes(bytes),
            Avatar::Url(url) => url.clone(),
        };
        if let Some(t) = self.avatars.borrow().get(&url) {
            return t.clone();
        }
        let request = url.clone();
        let texture = Bg::run(async move {
            let res = reqwest::get(&request).await?.error_for_status()?;
            res.bytes().await
        })
        .await
        .inspect_err(|e| tracing::debug!("failed to load avatar: {e:?}"))
        .ok()
        .and_then(|b| texture_from_bytes(&b));
        self.avatars.borrow_mut().insert(url, texture.clone());
        texture
    }
}

/// Decodes PNG, JPEG or SVG, the latter via gdk-pixbuf's librsvg loader.
pub(crate) fn texture_from_bytes(bytes: &[u8]) -> Option<gdk::Texture> {
    let bytes = glib::Bytes::from(bytes);
    if let Ok(t) = gdk::Texture::from_bytes(&bytes) {
        return Some(t);
    }
    let stream = gio::MemoryInputStream::from_bytes(&bytes);
    gtk::gdk_pixbuf::Pixbuf::from_stream(&stream, None::<&gio::Cancellable>)
        .ok()
        .map(|p| gdk::Texture::for_pixbuf(&p))
}
