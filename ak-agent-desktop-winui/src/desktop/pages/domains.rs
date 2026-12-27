use ak_agent::ui::{Badge, Tone, host_of};
use ak_platform::client::domain::{self, Domain};
use windows_reactor::{
    Border, Button, ButtonStyle, ComponentContext, ContentDialog, ContentDialogButton,
    ContentDialogResult, CornerRadius, FontIcon, FontWeight, Grid, GridLength, HorizontalAlignment,
    PasswordBox, TextBlock, TextBox, TextWrapping, TooltipExt as _, VerticalAlignment, View,
    ViewContext,
};

use crate::desktop::{
    style::{self, glyph},
    window::{MainWindow, Msg},
};

#[derive(Clone, Default)]
pub(crate) struct JoinForm {
    name: String,
    url: String,
    token: String,
}

#[derive(Default)]
pub(crate) struct State {
    domains: Option<Vec<Domain>>,
    busy: bool,
    error: Option<String>,
    join: Option<JoinForm>,
    confirm_leave: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum JoinField {
    Name,
    Url,
    Token,
}

#[derive(Clone)]
pub(crate) enum DomainMsg {
    Loaded(Result<Vec<Domain>, String>),
    OpenJoin,
    Field(JoinField, String),
    JoinClosed(ContentDialogResult),
    Leave(String),
    LeaveClosed(ContentDialogResult),
    /// Whether a join or leave worked; a successful join closes its dialog.
    Done(Result<(), String>),
}

fn msg(m: DomainMsg) -> Msg {
    Msg::Domain(m)
}

/// Domain names as sysd takes them.
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl MainWindow {
    pub(crate) fn domains_refresh(&self, ctx: &ComponentContext<Self>) {
        self.spawn(ctx, async {
            msg(DomainMsg::Loaded(
                domain::list().await.map_err(|e| format!("{e:#}")),
            ))
        });
    }

    fn domain_run(
        &mut self,
        ctx: &ComponentContext<Self>,
        work: impl Future<Output = eyre::Result<()>> + Send + 'static,
    ) {
        self.domains.busy = true;
        self.domains.error = None;
        self.spawn(ctx, async move {
            msg(DomainMsg::Done(work.await.map_err(|e| format!("{e:#}"))))
        });
    }

    pub(crate) fn domain_update(&mut self, m: DomainMsg, ctx: &ComponentContext<Self>) {
        let s = &mut self.domains;
        match m {
            DomainMsg::Loaded(Ok(d)) => s.domains = Some(d),
            DomainMsg::Loaded(Err(e)) => {
                s.domains = Some(Vec::new());
                s.error = Some(e);
            }
            DomainMsg::OpenJoin => {
                s.error = None;
                s.join = Some(JoinForm::default());
            }
            DomainMsg::Field(field, value) => {
                if let Some(f) = s.join.as_mut() {
                    match field {
                        JoinField::Name => f.name = value,
                        JoinField::Url => f.url = value,
                        JoinField::Token => f.token = value,
                    }
                }
            }
            // The dialog stays declared open while joining, so it comes back if dismissed.
            DomainMsg::JoinClosed(_) if s.busy => {}
            DomainMsg::JoinClosed(ContentDialogResult::Primary) => {
                let Some(f) = s.join.clone() else {
                    return;
                };
                if !valid_name(f.name.trim()) {
                    s.error = Some(
                        "The name may only contain letters, digits and dashes, and must start \
                         with a letter or digit."
                            .into(),
                    );
                    return;
                }
                if url::Url::parse(f.url.trim()).is_err() || f.token.is_empty() {
                    s.error = Some("Enter the authentik URL and the enrollment token.".into());
                    return;
                }
                self.domain_run(
                    ctx,
                    domain::join(f.name.trim().to_owned(), f.url.trim().to_owned(), f.token),
                );
            }
            DomainMsg::JoinClosed(_) => s.join = None,
            DomainMsg::Leave(name) => s.confirm_leave = Some(name),
            DomainMsg::LeaveClosed(ContentDialogResult::Primary) => {
                if let Some(name) = s.confirm_leave.take() {
                    self.domain_run(ctx, domain::leave(name));
                }
            }
            DomainMsg::LeaveClosed(_) => s.confirm_leave = None,
            DomainMsg::Done(result) => {
                s.busy = false;
                match result {
                    Ok(()) => s.join = None,
                    Err(e) => s.error = Some(e),
                }
                self.domains_refresh(ctx);
            }
        }
    }

    pub(crate) fn domain_dialogs(&self, ctx: &ViewContext<Self>) -> (ContentDialog, ContentDialog) {
        let t = self.theme;
        let s = &self.domains;
        let f = s.join.clone().unwrap_or_default();
        let field = |f: JoinField| {
            ctx.callback(move |v: std::rc::Rc<str>| msg(DomainMsg::Field(f, v.to_string())))
        };
        let mut body: Vec<View> = vec![
            TextBox::new()
                .header("Name")
                .placeholder_text("ak")
                .text(f.name)
                .is_enabled(!s.busy)
                .on_text_changed(field(JoinField::Name))
                .into(),
            TextBox::new()
                .header("authentik URL")
                .placeholder_text("https://authentik.company")
                .text(f.url)
                .is_enabled(!s.busy)
                .on_text_changed(field(JoinField::Url))
                .into(),
            PasswordBox::new()
                .header("Enrollment token")
                .password(f.token)
                .is_enabled(!s.busy)
                .on_password_changed(field(JoinField::Token))
                .into(),
        ];
        if let Some(e) = s.error.as_ref().filter(|_| s.join.is_some()) {
            body.push(
                TextBlock::new()
                    .text(e.clone())
                    .foreground(t.tone(Tone::Danger))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            );
        }
        let join = ContentDialog::new()
            .is_open(s.join.is_some())
            .title("Join domain")
            .content(style::column(12.0, body).min_width(400.0))
            .primary_button_text(if s.busy {
                "Waiting for an administrator…"
            } else {
                "Join"
            })
            .is_primary_button_enabled(!s.busy)
            .close_button_text(if s.busy { "" } else { "Cancel" })
            .default_button(ContentDialogButton::Primary)
            .on_closed(ctx.callback(|r| msg(DomainMsg::JoinClosed(r))));

        let name = s.confirm_leave.clone().unwrap_or_default();
        let leave = ContentDialog::new()
            .is_open(s.confirm_leave.is_some())
            .title(format!("Leave domain \"{name}\"?"))
            .content(
                TextBlock::new()
                    .text(format!(
                        "Users of {name} won't be able to log in to this device anymore. This \
                         asks for an administrator."
                    ))
                    .text_wrapping(TextWrapping::Wrap),
            )
            .primary_button_text("Leave")
            .close_button_text("Cancel")
            .default_button(ContentDialogButton::Close)
            .on_closed(ctx.callback(|r| msg(DomainMsg::LeaveClosed(r))));
        (join, leave)
    }

    fn domain_card(&self, d: &Domain, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let mut badges = Vec::new();
        match d.healthy {
            Some(true) => badges.push(t.badge(&Badge::new("Healthy", Tone::Success))),
            Some(false) => badges.push(t.badge(&Badge::new("Unhealthy", Tone::Danger))),
            None => {}
        }
        if d.managed {
            badges.push(t.badge(&Badge::new("Managed", Tone::Muted)));
        }
        let leave = Button::new()
            .is_enabled(!self.domains.busy && !d.managed)
            .on_click(ctx.message(msg(DomainMsg::Leave(d.name.clone()))))
            .content(
                TextBlock::new()
                    .text(if self.domains.busy {
                        "Waiting for an administrator…"
                    } else {
                        "Leave"
                    })
                    .foreground(t.tone(Tone::Danger)),
            );
        let leave: View = if d.managed {
            leave.tooltip("Managed by your organization")
        } else {
            leave.into()
        };
        let head = Grid::new()
            .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .children((
                Border::new()
                    .width(52.0)
                    .height(52.0)
                    .corner_radius(CornerRadius::uniform(26.0))
                    .background(t.subtle())
                    .content(
                        FontIcon::new()
                            .glyph(glyph::ORG)
                            .font_size(24.0)
                            .foreground(t.muted()),
                    ),
                style::column(
                    2.0,
                    vec![
                        TextBlock::new()
                            .text(d.name.clone())
                            .font_size(20.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .into(),
                        t.secondary(host_of(&d.url)).into(),
                        style::row(4.0, badges)
                            .margin(windows_reactor::Thickness::new(0.0, 4.0, 0.0, 0.0))
                            .into(),
                    ],
                )
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center),
                style::row(
                    8.0,
                    vec![
                        style::icon_button(glyph::OPEN, "Open authentik")
                            .on_click(ctx.message(Msg::OpenUrl(d.url.clone())))
                            .into(),
                        leave,
                    ],
                )
                .grid_column(2)
                .vertical_alignment(VerticalAlignment::Center),
            ));
        let mut children: Vec<View> = vec![
            head.into(),
            style::divider(t),
            style::facts(
                t,
                vec![
                    ("Server", d.url.clone()),
                    (
                        "Logins",
                        format!("Users of {} can log in to this device", d.name),
                    ),
                ],
            ),
        ];
        if let Some(e) = &self.domains.error {
            children.push(
                TextBlock::new()
                    .text(e.clone())
                    .foreground(t.tone(Tone::Danger))
                    .text_wrapping(TextWrapping::Wrap)
                    .margin(windows_reactor::Thickness::new(0.0, 8.0, 0.0, 0.0))
                    .into(),
            );
        }
        style::card(style::column(0.0, children)).into()
    }

    pub(crate) fn domains_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let description = "The authentik instance this device is joined to, which manages logins \
                           to it. Joining or leaving asks for an administrator.";
        let Some(domains) = &self.domains.domains else {
            return style::page(t, "Domain", description, Vec::new(), Vec::new());
        };
        // A device is joined to one domain in practice; with more, show the active one.
        let content = match domains
            .iter()
            .find(|d| d.active)
            .or_else(|| domains.first())
        {
            Some(d) => self.domain_card(d, ctx),
            None => style::card(
                t.empty_state(
                    glyph::ORG,
                    "Not joined to a domain",
                    "Your authentik administrator can give you an enrollment token for this \
                     device.",
                    Some(
                        Button::new()
                            .style(ButtonStyle::Accent)
                            .horizontal_alignment(HorizontalAlignment::Center)
                            .on_click(ctx.message(msg(DomainMsg::OpenJoin)))
                            .content("Join domain")
                            .into(),
                    ),
                ),
            )
            .into(),
        };
        style::page(t, "Domain", description, Vec::new(), vec![content])
    }
}
