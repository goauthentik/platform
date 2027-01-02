use std::collections::BTreeSet;

use ak_agent::ui::{
    Tone,
    authz::{Details, Filter, Process, Row},
};
use ak_platform_authz::{AuthOutcome, AuthRecord};
use windows_reactor::{
    Border, Button, ButtonStyle, ComponentContext, CornerRadius, Expander, FontIcon, Grid,
    GridLength, HorizontalAlignment, SelectorBar, SelectorBarItem, StackPanel, TextAlignment,
    TextBlock, Thickness, TooltipExt as _, VerticalAlignment, View, ViewContext, keyed,
};

use crate::desktop::{
    pages::profiles::ProfileMsg,
    style::{self, glyph},
    window::{MainWindow, Msg, avatar, ellipsis},
};

#[derive(Default)]
pub(crate) struct State {
    records: Option<Vec<AuthRecord>>,
    filter: Option<Filter>,
    /// Keys of the expanded rows.
    expanded: BTreeSet<String>,
    /// Mock data is shown, so it isn't replaced on refresh. Development builds only.
    mock: bool,
}

#[derive(Clone)]
pub(crate) enum AuthzMsg {
    Loaded(Vec<AuthRecord>),
    Filter(Filter),
    Expanded(String, bool),
    Refresh,
    #[cfg(debug_assertions)]
    Mock,
}

fn key(r: &AuthRecord) -> String {
    format!("{}-{}-{}", r.time, r.pid, r.target)
}

fn msg(m: AuthzMsg) -> Msg {
    Msg::Authz(m)
}

impl MainWindow {
    pub(crate) fn authz_refresh(&self, ctx: &ComponentContext<Self>) {
        if self.authz.mock {
            return;
        }
        self.spawn(ctx, async {
            msg(AuthzMsg::Loaded(ak_platform_authz::history()))
        });
    }

    pub(crate) fn authz_update(&mut self, m: AuthzMsg, ctx: &ComponentContext<Self>) {
        match m {
            AuthzMsg::Loaded(records) => self.authz.records = Some(records),
            AuthzMsg::Filter(f) => self.authz.filter = Some(f),
            AuthzMsg::Expanded(key, true) => {
                self.authz.expanded.insert(key);
            }
            AuthzMsg::Expanded(key, false) => {
                self.authz.expanded.remove(&key);
            }
            AuthzMsg::Refresh => {
                self.authz.mock = false;
                self.authz_refresh(ctx);
            }
            #[cfg(debug_assertions)]
            AuthzMsg::Mock => {
                self.authz.mock = true;
                self.authz.records = Some(ak_agent::ui::mock::authorizations());
            }
        }
    }

    fn show_profile_column(&self) -> bool {
        self.authz.mock || self.profiles.as_ref().is_some_and(|p| p.len() > 1)
    }

    fn columns(&self) -> Vec<GridLength> {
        let mut c = vec![
            GridLength::Pixel(28.0),
            GridLength::Star(1.2),
            GridLength::Star(1.5),
        ];
        if self.show_profile_column() {
            c.push(GridLength::Star(0.6));
        }
        c.extend([GridLength::Star(1.0), GridLength::Pixel(72.0)]);
        c
    }

    fn result_icon(&self, outcome: AuthOutcome, tone: Tone, label: &str) -> View {
        let icon = match outcome {
            AuthOutcome::Allowed => glyph::CHECK,
            AuthOutcome::Denied => glyph::CLOSE,
            AuthOutcome::Failed => glyph::WARNING,
        };
        Border::new()
            .width(28.0)
            .height(28.0)
            .corner_radius(CornerRadius::uniform(14.0))
            .background(self.theme.tint(tone))
            .automation_name(label)
            .content(
                FontIcon::new()
                    .glyph(icon)
                    .font_size(14.0)
                    .foreground(self.theme.tone(tone)),
            )
            .tooltip(label)
    }

    fn summary(&self, r: &AuthRecord, row: &Row) -> View {
        let t = self.theme;
        let app: View = match &row.icon {
            Some(icon) => avatar(t, Some(icon), 32.0),
            None => Border::new()
                .width(32.0)
                .height(32.0)
                .corner_radius(CornerRadius::uniform(4.0))
                .background(t.subtle())
                .content(
                    TextBlock::new()
                        .text(row.tile.clone())
                        .font_family(style::MONO)
                        .font_size(12.0)
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .vertical_alignment(VerticalAlignment::Center),
                )
                .into(),
        };
        let two_lines = |primary: &str, secondary: View| -> View {
            style::column(0.0, vec![ellipsis(primary).into(), secondary])
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        };
        let mut cells: Vec<View> = vec![
            self.result_icon(r.outcome, row.outcome.1, row.outcome.0),
            style::row(
                8.0,
                vec![
                    app,
                    two_lines(&row.name, t.caption(format!("PID {}", row.pid)).into()),
                ],
            )
            .into(),
            two_lines(
                &row.action,
                t.caption(row.target.clone())
                    .font_family(style::MONO)
                    .into(),
            )
            .tooltip(&row.target),
        ];
        if self.show_profile_column() {
            cells.push(
                ellipsis(row.profile.clone())
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
            );
        }
        let badges: Vec<View> = row
            .badges
            .iter()
            .map(|(b, tip)| t.badge_tip(b, tip))
            .collect();
        cells.push(
            style::column(
                4.0,
                vec![
                    style::row(4.0, badges).into(),
                    t.caption(row.decision).into(),
                ],
            )
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
        );
        cells.push(
            t.caption(row.time.clone())
                .text_alignment(TextAlignment::Right)
                .vertical_alignment(VerticalAlignment::Center)
                .tooltip(&row.time_full),
        );
        Grid::new()
            .columns(self.columns())
            .column_spacing(16.0)
            .children(
                cells
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| {
                        Border::new()
                            .grid_column(i32::try_from(i).unwrap_or_default())
                            .vertical_alignment(VerticalAlignment::Center)
                            .content(c)
                            .into()
                    })
                    .collect::<Vec<View>>(),
            )
            .into()
    }

    fn process(&self, p: &Process) -> View {
        let t = self.theme;
        let mut head: Vec<View> = vec![
            style::strong(p.name.clone()).into(),
            t.caption(p.meta.clone())
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        ];
        if let Some((b, tip)) = &p.signature {
            head.push(t.badge_tip(b, tip));
        }
        let mut lines: Vec<View> = vec![style::row(8.0, head).into()];
        if let Some(signer) = &p.signer {
            lines.push(t.caption(signer.clone()).into());
        }
        lines.push(
            t.caption(p.command.clone())
                .font_family(style::MONO)
                .is_text_selection_enabled(true)
                .tooltip(&p.command),
        );
        style::column(2.0, lines)
            .margin(Thickness::xy(12.0, 4.0))
            .into()
    }

    fn details(&self, r: &AuthRecord) -> View {
        let t = self.theme;
        let d = Details::new(r);
        let mut children: Vec<View> = Vec::new();
        if !d.request.is_empty() {
            let rows = d.request.len();
            let mut cells: Vec<View> = Vec::new();
            for (i, (label, value)) in d.request.iter().enumerate() {
                let row = i32::try_from(i).unwrap_or_default();
                cells.push(TextBlock::new().text(label.clone()).grid_row(row).into());
                cells.push(
                    TextBlock::new()
                        .text(value.clone())
                        .font_family(style::MONO)
                        .is_text_selection_enabled(true)
                        .grid_row(row)
                        .grid_column(1)
                        .into(),
                );
            }
            children.push(
                Grid::new()
                    .columns([GridLength::Auto, GridLength::STAR])
                    .rows(vec![GridLength::Auto; rows])
                    .column_spacing(16.0)
                    .row_spacing(4.0)
                    .children(cells)
                    .into(),
            );
        }
        if d.no_caller {
            children.push(t.caption("No details about the caller.").into());
        }
        for n in &d.notices {
            children.push(
                TextBlock::new()
                    .text(n.clone())
                    .foreground(t.tone(Tone::Warning))
                    .text_wrapping(windows_reactor::TextWrapping::Wrap)
                    .into(),
            );
        }
        if let Some(a) = &d.ai_agent {
            children.push(t.caption(a.clone()).into());
        }
        if let Some(app) = &d.app {
            children.push(t.caption(app.clone()).font_family(style::MONO).into());
        }
        if !d.chain.is_empty() {
            children.push(
                Border::new()
                    .border_brush(t.divider())
                    .border_thickness(Thickness::new(2.0, 0.0, 0.0, 0.0))
                    .content(style::column(
                        0.0,
                        d.chain.iter().map(|p| self.process(p)).collect(),
                    ))
                    .into(),
            );
        }
        style::column(8.0, children).into()
    }

    fn filters(&self, records: &[AuthRecord], ctx: &ViewContext<Self>) -> View {
        let current = self.authz.filter.unwrap_or(Filter::All);
        SelectorBar::new()
            .items(
                Filter::ALL
                    .iter()
                    .map(|f| {
                        SelectorBarItem::new()
                            .text(format!("{}  {}", f.label(), f.count(records)))
                            .is_selected(*f == current)
                    })
                    .map(View::from)
                    .collect::<Vec<_>>(),
            )
            .on_selected_text_changed(ctx.callback(|text: Option<std::rc::Rc<str>>| {
                let f = Filter::ALL
                    .into_iter()
                    .find(|f| text.as_deref().is_some_and(|t| t.starts_with(f.label())))
                    .unwrap_or(Filter::All);
                msg(AuthzMsg::Filter(f))
            }))
            .into()
    }

    pub(crate) fn authorizations_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let actions: Vec<View> = vec![
            #[cfg(debug_assertions)]
            Button::new()
                .on_click(ctx.message(msg(AuthzMsg::Mock)))
                .content("Fill with mock data")
                .into(),
            style::icon_button(glyph::REFRESH, "Refresh")
                .on_click(ctx.message(msg(AuthzMsg::Refresh)))
                .into(),
        ];

        let content: Vec<View> = if self.active_profile().is_none() && !self.authz.mock {
            vec![
                style::card(
                    t.empty_state(
                        glyph::SHIELD,
                        "Connect to authentik",
                        "Set up a profile to sign in to your authentik instance. Apps on this \
                         device can then request access to your account, and every request shows \
                         up here.",
                        Some(
                            Button::new()
                                .style(ButtonStyle::Accent)
                                .horizontal_alignment(HorizontalAlignment::Center)
                                .on_click(ctx.message(Msg::Profile(ProfileMsg::Add)))
                                .content("Add profile")
                                .into(),
                        ),
                    ),
                )
                .into(),
            ]
        } else {
            let all = self.authz.records.as_deref().unwrap_or_default();
            let filter = self.authz.filter.unwrap_or(Filter::All);
            let records: Vec<_> = all.iter().filter(|r| filter.matches(r)).collect();
            let list: View = if records.is_empty() {
                style::card(t.empty_state(
                    glyph::SHIELD,
                    "No authorizations yet",
                    "When an app on this device asks to use your account, it shows up here.",
                    None,
                ))
                .into()
            } else {
                let mut heads = vec!["", "Requested by", "Action · target"];
                if self.show_profile_column() {
                    heads.push("Profile");
                }
                heads.extend(["Decision", "Time"]);
                let last = heads.len() - 1;
                let head = Grid::new()
                    .columns(self.columns())
                    .column_spacing(16.0)
                    // Lines up with the expander headers' padding and chevron.
                    .margin(Thickness::new(17.0, 0.0, 57.0, 0.0))
                    .children(
                        heads
                            .into_iter()
                            .enumerate()
                            .map(|(i, h)| {
                                t.caption(h)
                                    .font_weight(windows_reactor::FontWeight::SEMI_BOLD)
                                    .text_alignment(if i == last {
                                        TextAlignment::Right
                                    } else {
                                        TextAlignment::Left
                                    })
                                    .grid_column(i32::try_from(i).unwrap_or_default())
                                    .into()
                            })
                            .collect::<Vec<View>>(),
                    );
                let rows = records.iter().map(|r| {
                    let k = key(r);
                    let row = Row::new(r);
                    let expanded = self.authz.expanded.contains(&k);
                    let k2 = k.clone();
                    keyed(
                        k,
                        Expander::new()
                            .horizontal_alignment(HorizontalAlignment::Stretch)
                            .horizontal_content_alignment(HorizontalAlignment::Stretch)
                            .is_expanded(expanded)
                            .on_is_expanded_changed(
                                ctx.callback(move |on| msg(AuthzMsg::Expanded(k2.clone(), on))),
                            )
                            .header(
                                Border::new()
                                    .padding(Thickness::xy(0.0, 8.0))
                                    .content(self.summary(r, &row)),
                            )
                            .content(if expanded {
                                self.details(r)
                            } else {
                                StackPanel::new().into()
                            }),
                    )
                });
                style::column(
                    4.0,
                    vec![
                        head.into(),
                        StackPanel::new().spacing(4.0).keyed_children(rows).into(),
                    ],
                )
                .into()
            };
            vec![self.filters(all, ctx), list]
        };

        style::page(
            t,
            "Authorizations",
            "Requests by other processes to use your account since authentik Agent was started.",
            actions,
            content,
        )
    }
}
