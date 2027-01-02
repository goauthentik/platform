use ak_agent::ui::{
    Badge, Tone,
    profile::{ProfileSummary, format_date_time},
};
use windows_reactor::{
    Button, ButtonStyle, ComponentContext, ContentDialog, ContentDialogButton, ContentDialogResult,
    FontIcon, FontWeight, Grid, GridLength, HorizontalAlignment, HyperlinkButton, Key, Menu,
    MenuExt as _, MenuItem, TextBlock, TextBox, TextWrapping, TooltipExt as _, VerticalAlignment,
    View, ViewContext,
};

use crate::desktop::{
    platform,
    style::{self, glyph},
    window::{MainWindow, Msg, avatar},
};

/// The add profile and sign in again dialog.
#[derive(Clone, Default)]
pub(crate) struct Dialog {
    /// Signs in to this existing profile again instead of adding one.
    reauth: Option<String>,
    url: String,
    name: String,
    client_id: String,
    app_slug: String,
    busy: bool,
    verification_url: Option<String>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) dialog: Option<Dialog>,
    /// Profile whose deletion awaits confirmation.
    confirm_delete: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Field {
    Url,
    Name,
    ClientId,
    AppSlug,
}

#[derive(Clone)]
pub(crate) enum ProfileMsg {
    Add,
    Reauth(String),
    Field(Field, String),
    DialogClosed(ContentDialogResult),
    VerificationUrl(String),
    SignedIn(Result<(), String>),
    Activate(String),
    Menu(String, String),
    DeleteClosed(ContentDialogResult),
    Done(Result<(), String>),
}

fn msg(m: ProfileMsg) -> Msg {
    Msg::Profile(m)
}

impl MainWindow {
    fn sign_in(&mut self, ctx: &ComponentContext<Self>) {
        let Some(d) = self.profile.dialog.as_mut() else {
            return;
        };
        if d.reauth.is_none() {
            let missing = [&d.url, &d.name, &d.client_id, &d.app_slug]
                .iter()
                .any(|f| f.trim().is_empty());
            if missing {
                d.error = Some("Fill in all fields.".into());
                return;
            }
            if url::Url::parse(d.url.trim()).is_err() {
                d.error = Some("Enter a valid URL, e.g. https://authentik.company.".into());
                return;
            }
        }
        d.busy = true;
        d.error = None;
        let d = d.clone();
        let agent = self.shared.agent.clone();
        let progress = ctx.completion();
        self.spawn(ctx, async move {
            // The device flow's URL; it's opened, and shown as a fallback link.
            let on_url = move |url: url::Url| {
                _ = progress.complete(msg(ProfileMsg::VerificationUrl(url.to_string())));
                platform::open_url(url.as_str());
                Ok(())
            };
            let result = match &d.reauth {
                Some(name) => agent.reauth(name, on_url).await,
                None => {
                    agent
                        .login(
                            d.name.trim(),
                            d.url.trim().to_owned(),
                            d.client_id.trim().to_owned(),
                            d.app_slug.trim().to_owned(),
                            on_url,
                        )
                        .await
                }
            };
            msg(ProfileMsg::SignedIn(result.map_err(|e| format!("{e:#}"))))
        });
    }

    pub(crate) fn profile_update(&mut self, m: ProfileMsg, ctx: &ComponentContext<Self>) {
        match m {
            ProfileMsg::Add => {
                self.profile.dialog = Some(Dialog {
                    url: if cfg!(debug_assertions) {
                        "http://localhost:9000".into()
                    } else {
                        String::new()
                    },
                    name: "default".into(),
                    client_id: "authentik-cli".into(),
                    app_slug: "authentik-cli".into(),
                    ..Default::default()
                });
            }
            ProfileMsg::Reauth(name) => {
                // Nothing to fill in, so go straight to the browser.
                self.profile.dialog = Some(Dialog {
                    reauth: Some(name),
                    ..Default::default()
                });
                self.sign_in(ctx);
            }
            ProfileMsg::Field(field, value) => {
                if let Some(d) = self.profile.dialog.as_mut() {
                    match field {
                        Field::Url => d.url = value,
                        Field::Name => d.name = value,
                        Field::ClientId => d.client_id = value,
                        Field::AppSlug => d.app_slug = value,
                    }
                }
            }
            // While signing in the dialog stays declared open, so closing it reopens it.
            ProfileMsg::DialogClosed(_) if self.profile.dialog.as_ref().is_some_and(|d| d.busy) => {
            }
            ProfileMsg::DialogClosed(ContentDialogResult::Primary) => self.sign_in(ctx),
            ProfileMsg::DialogClosed(_) => self.profile.dialog = None,
            ProfileMsg::VerificationUrl(url) => {
                if let Some(d) = self.profile.dialog.as_mut() {
                    d.verification_url = Some(url);
                }
            }
            ProfileMsg::SignedIn(Ok(())) => {
                self.profile.dialog = None;
                self.reload(ctx);
            }
            ProfileMsg::SignedIn(Err(e)) => {
                if let Some(d) = self.profile.dialog.as_mut() {
                    d.busy = false;
                    d.verification_url = None;
                    d.error = Some(e);
                }
            }
            ProfileMsg::Activate(name) => {
                self.profile.error = None;
                let agent = self.shared.agent.clone();
                self.spawn(ctx, async move {
                    msg(ProfileMsg::Done(
                        agent
                            .switch_profile(&name)
                            .await
                            .map_err(|e| format!("{e:#}")),
                    ))
                });
            }
            ProfileMsg::Menu(name, key) => match key.as_str() {
                "reauth" => self.profile_update(ProfileMsg::Reauth(name), ctx),
                "open" => {
                    if let Some(p) = self.profiles.iter().flatten().find(|p| p.name == name) {
                        platform::open_url(&p.authentik_url);
                    }
                }
                "delete" => self.profile.confirm_delete = Some(name),
                _ => {}
            },
            ProfileMsg::DeleteClosed(ContentDialogResult::Primary) => {
                let Some(name) = self.profile.confirm_delete.take() else {
                    return;
                };
                self.profile.error = None;
                let agent = self.shared.agent.clone();
                self.spawn(ctx, async move {
                    msg(ProfileMsg::Done(
                        agent
                            .delete_profile(&name)
                            .await
                            .map_err(|e| format!("failed to delete profile: {e:#}")),
                    ))
                });
            }
            ProfileMsg::DeleteClosed(_) => self.profile.confirm_delete = None,
            ProfileMsg::Done(result) => {
                if let Err(e) = result {
                    tracing::warn!("profile action failed: {e}");
                    self.profile.error = Some(e);
                }
                self.reload(ctx);
            }
        }
    }

    /// The dialogs of this page, attached at the window's root so any page can open them.
    pub(crate) fn profile_dialogs(
        &self,
        ctx: &ViewContext<Self>,
    ) -> (ContentDialog, ContentDialog) {
        let t = self.theme;
        let d = self.profile.dialog.clone().unwrap_or_default();
        let title = if d.reauth.is_some() {
            "Sign in again"
        } else {
            "Add profile"
        };
        let field =
            |header: &str, value: &str, placeholder: &str, f: Field| -> View {
                TextBox::new()
                    .header(header)
                    .text(value)
                    .placeholder_text(placeholder)
                    .is_enabled(!d.busy)
                    .on_text_changed(ctx.callback(move |v: std::rc::Rc<str>| {
                        msg(ProfileMsg::Field(f, v.to_string()))
                    }))
                    .into()
            };
        let mut body: Vec<View> = match &d.reauth {
            Some(name) => vec![
                TextBlock::new()
                    .text(format!(
                        "Sign in to profile \"{name}\" again in your browser to continue."
                    ))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            ],
            None => vec![
                field(
                    "authentik URL",
                    &d.url,
                    "https://authentik.company",
                    Field::Url,
                ),
                field("Profile name", &d.name, "", Field::Name),
                field("Client ID", &d.client_id, "", Field::ClientId),
                field("Application slug", &d.app_slug, "", Field::AppSlug),
            ],
        };
        if d.busy {
            body.push(
                style::row(
                    8.0,
                    vec![
                        windows_reactor::ProgressRing::new()
                            .is_active(true)
                            .width(16.0)
                            .height(16.0)
                            .into(),
                        t.caption("Waiting for authentication…").into(),
                    ],
                )
                .into(),
            );
        }
        if let Some(url) = &d.verification_url {
            body.push(
                style::row(
                    0.0,
                    vec![
                        t.caption("If your browser didn't open, ")
                            .vertical_alignment(VerticalAlignment::Center)
                            .into(),
                        HyperlinkButton::new()
                            .on_click(ctx.message(Msg::OpenUrl(url.clone())))
                            .content("open this link")
                            .into(),
                    ],
                )
                .into(),
            );
        }
        if let Some(e) = &d.error {
            body.push(
                TextBlock::new()
                    .text(e.clone())
                    .foreground(t.tone(Tone::Danger))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            );
        }
        let setup = ContentDialog::new()
            .is_open(self.profile.dialog.is_some())
            .title(title)
            .primary_button_text(if d.busy {
                "Authenticating…"
            } else {
                "Continue"
            })
            .is_primary_button_enabled(!d.busy)
            .close_button_text(if d.busy { "" } else { "Cancel" })
            .default_button(ContentDialogButton::Primary)
            .content(style::column(12.0, body).min_width(400.0))
            .on_closed(ctx.callback(|r| msg(ProfileMsg::DialogClosed(r))));

        let name = self.profile.confirm_delete.clone().unwrap_or_default();
        let delete = ContentDialog::new()
            .is_open(self.profile.confirm_delete.is_some())
            .title(format!("Delete profile \"{name}\"?"))
            .content(
                TextBlock::new()
                    .text("Its tokens and keys are removed from this device.")
                    .text_wrapping(TextWrapping::Wrap),
            )
            .primary_button_text("Delete")
            .close_button_text("Cancel")
            .default_button(ContentDialogButton::Close)
            .on_closed(ctx.callback(|r| msg(ProfileMsg::DeleteClosed(r))));
        (setup, delete)
    }

    fn profile_card(&self, p: &ProfileSummary, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let active = p.name == self.active;
        let mut title: Vec<View> = vec![
            TextBlock::new()
                .text(p.name.clone())
                .font_size(20.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .into(),
        ];
        if active {
            title.push(t.badge(&Badge::new("Active", Tone::Primary)));
        }
        let mut badges = vec![t.badge(&p.status_badge())];
        if p.dpop_bound {
            badges.push(t.badge_tip(
                &Badge::new("Key-bound", Tone::Primary),
                "Tokens are bound to a key on this device (DPoP)",
            ));
        }
        let mut actions: Vec<View> = Vec::new();
        if !active {
            actions.push(
                Button::new()
                    .on_click(ctx.message(msg(ProfileMsg::Activate(p.name.clone()))))
                    .content("Activate")
                    .into(),
            );
        }
        let name = p.name.clone();
        actions.push(
            Button::new()
                .style(ButtonStyle::Subtle)
                .automation_name(format!("Actions for {}", p.name))
                .content(FontIcon::new().glyph(glyph::MORE).font_size(16.0))
                .menu(Menu::new(
                    [
                        MenuItem::item("reauth", "Sign in again"),
                        MenuItem::item("open", "Open authentik"),
                        MenuItem::separator("sep"),
                        MenuItem::item("delete", "Delete"),
                    ],
                    ctx.callback(move |key: Key| {
                        msg(ProfileMsg::Menu(
                            name.clone(),
                            key.as_str().unwrap_or_default().to_owned(),
                        ))
                    }),
                ))
                .tooltip("More actions"),
        );
        let head = Grid::new()
            .columns([GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .column_spacing(16.0)
            .children((
                avatar(t, p.avatar.as_ref(), 52.0),
                style::column(
                    2.0,
                    vec![
                        style::row(8.0, title).into(),
                        t.secondary(p.account()).into(),
                        style::row(4.0, badges)
                            .margin(windows_reactor::Thickness::new(0.0, 4.0, 0.0, 0.0))
                            .into(),
                    ],
                )
                .grid_column(1)
                .vertical_alignment(VerticalAlignment::Center),
                style::row(8.0, actions)
                    .grid_column(2)
                    .vertical_alignment(VerticalAlignment::Center),
            ));
        style::card(style::column(
            0.0,
            vec![
                head.into(),
                style::divider(t),
                style::facts(
                    t,
                    vec![
                        ("Server", p.authentik_url.clone()),
                        ("Session key", p.session_key().to_owned()),
                        ("Last renewed", format_date_time(p.last_renewed)),
                        ("Next renewal", format_date_time(p.next_renew)),
                    ],
                ),
            ],
        ))
        .into()
    }

    pub(crate) fn profiles_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let add = |ctx: &ViewContext<Self>| -> View {
            style::icon_button(glyph::ADD, "Add profile")
                .style(ButtonStyle::Accent)
                .on_click(ctx.message(msg(ProfileMsg::Add)))
                .into()
        };
        let mut content: Vec<View> = Vec::new();
        if let Some(e) = &self.profile.error {
            content.push(
                TextBlock::new()
                    .text(e.clone())
                    .foreground(t.tone(Tone::Danger))
                    .into(),
            );
        }
        let profiles = self.profiles.as_deref().unwrap_or_default();
        if profiles.is_empty() {
            content.push(
                style::card(
                    t.empty_state(
                        glyph::CONTACT,
                        "No profiles",
                        "Add a profile to connect this device to your authentik account.",
                        Some(
                            Button::new()
                                .style(ButtonStyle::Accent)
                                .horizontal_alignment(HorizontalAlignment::Center)
                                .on_click(ctx.message(msg(ProfileMsg::Add)))
                                .content("Add profile")
                                .into(),
                        ),
                    ),
                )
                .into(),
            );
        }
        content.extend(profiles.iter().map(|p| self.profile_card(p, ctx)));
        style::page(
            t,
            "Profiles",
            "Each profile connects this device to one authentik account. Apps use the active \
             profile.",
            vec![add(ctx)],
            content,
        )
    }
}
