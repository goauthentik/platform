//! How to point SSH at the agent, and where other hosts go.

use std::rc::Rc;

use adw::prelude::*;
use ak_agent::{
    config::Settings,
    ssh::status::SshConfig,
    ui::{
        Tone,
        ssh::{
            Fallback, profile_snippet, shell_snippet, ssh_config_snippet, status_badge, status_hint,
        },
    },
};
use gtk::glib;

use super::PageView;
use crate::{
    ctx::Ctx,
    rt::Bg,
    widgets::{self, PageFrame},
};

pub(crate) struct Ssh {
    ctx: Rc<Ctx>,
    frame: PageFrame,
    badge: gtk::Box,
}

impl Ssh {
    pub(crate) fn new(ctx: &Rc<Ctx>) -> Rc<Self> {
        Rc::new(Self {
            ctx: Rc::clone(ctx),
            frame: PageFrame::new(
                "Signs SSH connections to authentik-managed hosts with your active profile. Each \
                 use goes through Authorizations.",
            ),
            badge: gtk::Box::builder().valign(gtk::Align::Center).build(),
        })
    }

    fn group(title: &str) -> adw::PreferencesGroup {
        adw::PreferencesGroup::builder().title(title).build()
    }

    fn render(&self, config: &SshConfig, settings: &Settings) {
        self.frame.clear();
        widgets::clear(&self.badge);
        if let Some(ssh) = &self.ctx.shell.borrow().ssh {
            self.badge
                .append(&widgets::badge(&status_badge(ssh.status)));
            let (hint, agent) = status_hint(ssh);
            let status = Self::group("Setup status");
            status.add(&widgets::text(hint, &[]));
            if let Some(agent) = agent {
                let l = widgets::text(&agent, &["monospace", "dim-label", "caption"]);
                l.set_selectable(true);
                l.set_margin_top(6);
                status.add(&l);
            }
            self.frame.add(&status);
        }

        let usage = Self::group("Use it in SSH");
        let snippets = gtk::Box::new(gtk::Orientation::Vertical, 8);
        snippets.append(&widgets::markup(
            &widgets::rich("Add this to `~/.ssh/config`:"),
            &["dim-label"],
        ));
        snippets.append(&widgets::code_block(&ssh_config_snippet(
            &config.socket_path,
        )));
        snippets.append(&widgets::text(
            "Or set it for your current shell:",
            &["dim-label"],
        ));
        snippets.append(&widgets::code_block(&shell_snippet(&config.socket_path)));
        usage.add(&snippets);

        self.frame.add(&usage);

        if !config.profile_socket_paths.is_empty() {
            let profiles = Self::group("Profile agents");
            profiles.set_description(Some(
                "To always use a specific profile regardless of the active one, use that \
                 profile's socket instead:",
            ));
            let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
            for (name, path) in &config.profile_socket_paths {
                b.append(&widgets::text(name, &["heading"]));
                b.append(&widgets::code_block(&profile_snippet(path)));
            }
            profiles.add(&b);
            self.frame.add(&profiles);
        }

        let model = Fallback::new(config, settings);
        let fallback = Self::group("Fallback agent");
        fallback.set_description(Some(&glib::markup_escape_text(&model.intro())));
        if !model.hosts.is_empty() {
            let list = widgets::boxed_list();
            list.set_margin_top(6);
            for (host, source) in &model.hosts {
                let row = adw::ActionRow::builder()
                    .title(format!("<tt>{}</tt>", glib::markup_escape_text(host)))
                    .build();
                row.add_suffix(&widgets::tone_badge(source, Tone::Muted));
                list.append(&row);
            }
            fallback.add(&widgets::text(model.hosts_intro(), &["dim-label"]));
            fallback.add(&list);
        }
        self.frame.add(&fallback);
    }
}

impl PageView for Ssh {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn actions(&self) -> Option<gtk::Widget> {
        Some(self.badge.clone().upcast())
    }

    fn refresh(self: Rc<Self>) {
        let agent = self.ctx.agent.clone();
        glib::spawn_future_local(async move {
            let res = Bg::run(async move {
                let config = ak_agent::ssh::status::config(&agent).await?;
                eyre::Ok((config, agent.settings().await))
            })
            .await;
            match res {
                Ok((config, settings)) => self.render(&config, &settings),
                Err(e) => tracing::warn!("failed to load SSH config: {e:?}"),
            }
        });
    }
}
