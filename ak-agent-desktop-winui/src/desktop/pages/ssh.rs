use ak_agent::ui::{
    Badge, Tone,
    ssh::{
        Fallback, profile_snippet, shell_snippet, ssh_config_snippet, status_badge, status_hint,
    },
};
use windows_reactor::{Grid, GridLength, TextBlock, VerticalAlignment, View, ViewContext};

use crate::desktop::{
    style,
    window::{MainWindow, Msg},
};

impl MainWindow {
    /// A code block whose copy button shows a checkmark after copying.
    pub(crate) fn snippet(&self, key: &str, text: &str, ctx: &ViewContext<Self>) -> View {
        self.theme.code(
            text,
            self.copied.as_deref() == Some(key),
            ctx.message(Msg::Copy(key.to_owned(), text.to_owned())),
        )
    }

    pub(crate) fn ssh_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let actions = self
            .ssh_status
            .as_ref()
            .map_or_default(|s| vec![t.badge(&status_badge(s.status))]);
        let description = "Signs SSH connections to authentik-managed hosts with your active \
                           profile. Each use goes through Authorizations.";
        let Some(c) = &self.ssh_config else {
            return style::page(t, "SSH Agent", description, actions, Vec::new());
        };

        let mut status: Vec<View> = vec![style::card_title("Setup status").into()];
        match &self.ssh_status {
            Some(s) => {
                let (hint, agent) = status_hint(s);
                status.push(t.caption(hint).into());
                if let Some(agent) = agent {
                    status.push(
                        t.caption(agent)
                            .font_family(style::MONO)
                            .is_text_selection_enabled(true)
                            .into(),
                    );
                }
            }
            None => status.push(t.caption("Checking…").into()),
        }
        let usage = style::column(
            4.0,
            vec![
                style::card_title("Use it in SSH").into(),
                t.caption("Add this to ~/.ssh/config:").into(),
                self.snippet("ssh-config", &ssh_config_snippet(&c.socket_path), ctx),
                t.caption("Or set it for your current shell:").into(),
                self.snippet("ssh-shell", &shell_snippet(&c.socket_path), ctx),
            ],
        );
        let top = Grid::new()
            .columns([GridLength::STAR, GridLength::STAR])
            .column_spacing(16.0)
            .children((
                style::card(style::column(8.0, status))
                    .vertical_alignment(VerticalAlignment::Stretch),
                style::card(usage).grid_column(1),
            ));
        let mut content: Vec<View> = vec![top.into()];

        if !c.profile_socket_paths.is_empty() {
            let mut children: Vec<View> = vec![
                style::card_title("Profile agents").into(),
                t.caption(
                    "To always use a specific profile regardless of the active one, use that \
                     profile's socket instead:",
                )
                .into(),
            ];
            for (name, path) in &c.profile_socket_paths {
                children.push(style::strong(name.clone()).into());
                children.push(self.snippet(
                    &format!("ssh-profile-{name}"),
                    &profile_snippet(path),
                    ctx,
                ));
            }
            content.push(style::card(style::column(4.0, children)).into());
        }

        let settings = self.settings.as_ref().map_or_default(|s| s.effective());
        let fallback = Fallback::new(c, &settings);
        let mut children: Vec<View> = vec![
            style::card_title("Fallback agent").into(),
            t.caption(fallback.intro()).into(),
        ];
        if !fallback.hosts.is_empty() {
            children.push(t.caption(fallback.hosts_intro()).into());
            for (host, source) in &fallback.hosts {
                children.push(style::divider_thin(t));
                children.push(
                    style::row(
                        8.0,
                        vec![
                            TextBlock::new()
                                .text(host.clone())
                                .font_family(style::MONO)
                                .vertical_alignment(VerticalAlignment::Center)
                                .into(),
                            t.badge(&Badge::new(*source, Tone::Muted)),
                        ],
                    )
                    .into(),
                );
            }
        }
        content.push(style::card(style::column(6.0, children)).into());
        style::page(t, "SSH Agent", description, actions, content)
    }
}
