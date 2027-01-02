use ak_agent::{
    diagnostics::Report,
    ui::{
        Tone,
        diagnostics::{Block, Card, Cell, Page as DiagPage, Span},
    },
};
use windows_reactor::{
    Button, CheckBox, ComponentContext, Expander, FontWeight, Grid, GridLength,
    HorizontalAlignment, TextBlock, TextWrapping, Thickness, VerticalAlignment, View, ViewContext,
};

use crate::desktop::{
    style::{self, MONO},
    window::{MainWindow, Msg},
};

const COPY_KEY: &str = "diagnostics-report";

#[derive(Default)]
pub(crate) struct State {
    page: Option<Box<DiagPage>>,
    loading: bool,
    system_logs: bool,
    logs: Option<String>,
    logs_loading: bool,
    error: Option<String>,
}

#[derive(Clone)]
pub(crate) enum DiagMsg {
    Refresh,
    Loaded(Box<DiagPage>),
    SystemLogs(bool),
    LoadLogs,
    Logs(Result<String, String>),
}

fn msg(m: DiagMsg) -> Msg {
    Msg::Diag(m)
}

impl MainWindow {
    pub(crate) fn diag_refresh(&mut self, ctx: &ComponentContext<Self>) {
        self.diag.loading = true;
        let agent = self.shared.agent.clone();
        self.spawn(ctx, async move {
            let report = Report::gather(&agent).await;
            msg(DiagMsg::Loaded(Box::new(DiagPage::new(&report))))
        });
    }

    pub(crate) fn diag_update(&mut self, m: DiagMsg, ctx: &ComponentContext<Self>) {
        match m {
            DiagMsg::Refresh => self.diag_refresh(ctx),
            DiagMsg::Loaded(page) => {
                self.diag.loading = false;
                self.diag.page = Some(page);
            }
            DiagMsg::SystemLogs(on) => self.diag.system_logs = on,
            DiagMsg::LoadLogs => {
                self.diag.logs_loading = true;
                let system = self.diag.system_logs;
                self.spawn(ctx, async move {
                    msg(DiagMsg::Logs(
                        ak_agent::diagnostics::logs(system)
                            .await
                            .map_err(|e| format!("{e:#}")),
                    ))
                });
            }
            DiagMsg::Logs(result) => {
                self.diag.logs_loading = false;
                match result {
                    Ok(logs) => {
                        self.diag.logs = Some(logs);
                        self.diag.error = None;
                    }
                    Err(e) => self.diag.error = Some(e),
                }
            }
        }
    }

    fn spans(&self, cell: &Cell) -> View {
        let t = self.theme;
        if cell.is_empty() {
            return t.caption("—").into();
        }
        let views: Vec<View> = cell
            .iter()
            .map(|s| match s {
                Span::Text(s) => TextBlock::new()
                    .text(s.clone())
                    .text_wrapping(TextWrapping::Wrap)
                    .is_text_selection_enabled(true)
                    .into(),
                Span::Code(s) => TextBlock::new()
                    .text(s.clone())
                    .font_family(MONO)
                    .font_size(12.0)
                    .text_wrapping(TextWrapping::Wrap)
                    .is_text_selection_enabled(true)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
                Span::Muted(s) => t.secondary(s.clone()).into(),
                Span::Error(s) => TextBlock::new()
                    .text(s.clone())
                    .foreground(t.tone(Tone::Danger))
                    .text_wrapping(TextWrapping::Wrap)
                    .is_text_selection_enabled(true)
                    .into(),
                Span::Badge(b) => t.badge(b),
            })
            .collect();
        if views.len() == 1 {
            views
                .into_iter()
                .next()
                .unwrap_or_else(|| t.caption("—").into())
        } else {
            style::row(6.0, views).into()
        }
    }

    fn block(&self, b: &Block, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        match b {
            Block::Intro(s) => t.secondary(s.clone()).into(),
            Block::Error(s) => TextBlock::new()
                .text(s.clone())
                .foreground(t.tone(Tone::Danger))
                .text_wrapping(TextWrapping::Wrap)
                .into(),
            Block::Heading(s) => style::strong(s.clone())
                .margin(Thickness::new(0.0, 8.0, 0.0, 0.0))
                .into(),
            Block::List(items) => {
                let mut cells: Vec<View> = Vec::new();
                for (i, (label, value)) in items.iter().enumerate() {
                    let row = i32::try_from(i).unwrap_or_default();
                    cells.push(t.secondary(label.clone()).grid_row(row).into());
                    cells.push(
                        Grid::new()
                            .grid_row(row)
                            .grid_column(1)
                            .children([self.spans(value)])
                            .into(),
                    );
                }
                Grid::new()
                    .columns([GridLength::Pixel(160.0), GridLength::STAR])
                    .rows(vec![GridLength::Auto; items.len()])
                    .column_spacing(16.0)
                    .row_spacing(6.0)
                    .children(cells)
                    .into()
            }
            Block::Table { headers, rows } => {
                let count = rows
                    .iter()
                    .map(Vec::len)
                    .chain([headers.len()])
                    .max()
                    .unwrap_or(1);
                // Columns holding code (paths, thumbprints) take the spare width; the rest fit
                // their content, so short labels and badges don't get squeezed.
                let mut widths: Vec<GridLength> = (0..count)
                    .map(|c| {
                        let code = rows.iter().any(|r| {
                            r.get(c)
                                .is_some_and(|cell| cell.iter().any(|s| matches!(s, Span::Code(_))))
                        });
                        if code {
                            GridLength::STAR
                        } else {
                            GridLength::Auto
                        }
                    })
                    .collect();
                if !widths.contains(&GridLength::STAR)
                    && let Some(last) = widths.last_mut()
                {
                    *last = GridLength::STAR;
                }
                let offset = usize::from(!headers.is_empty());
                let mut cells: Vec<View> = Vec::new();
                for (c, h) in headers.iter().enumerate() {
                    cells.push(
                        t.caption(h.clone())
                            .font_weight(FontWeight::SEMI_BOLD)
                            .grid_column(i32::try_from(c).unwrap_or_default())
                            .into(),
                    );
                }
                for (r, row) in rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        cells.push(
                            Grid::new()
                                .grid_row(i32::try_from(r + offset).unwrap_or_default())
                                .grid_column(i32::try_from(c).unwrap_or_default())
                                .children([self.spans(cell)])
                                .into(),
                        );
                    }
                }
                Grid::new()
                    .columns(widths)
                    .rows(vec![GridLength::Auto; rows.len() + offset])
                    .column_spacing(16.0)
                    .row_spacing(8.0)
                    .children(cells)
                    .into()
            }
            Block::Code { summary, text } => {
                let key = format!("diag-code-{summary}");
                let copied = self.copied.as_deref() == Some(key.as_str());
                let on_copy = ctx.callback({
                    let text = text.clone();
                    move |()| Msg::Copy(key.clone(), text.clone())
                });
                Expander::new()
                    .header(summary.clone())
                    .horizontal_alignment(HorizontalAlignment::Stretch)
                    .horizontal_content_alignment(HorizontalAlignment::Stretch)
                    .content(t.code(text, copied, on_copy))
                    .into()
            }
        }
    }

    fn diag_card(&self, card: &Card, ctx: &ViewContext<Self>) -> View {
        let mut children: Vec<View> = vec![style::card_title(card.title.clone()).into()];
        children.extend(card.blocks.iter().map(|b| self.block(b, ctx)));
        style::card(style::column(10.0, children))
            .vertical_alignment(VerticalAlignment::Stretch)
            .into()
    }

    fn checks_card(&self, page: &DiagPage) -> View {
        let t = self.theme;
        let mut children: Vec<View> = vec![
            style::row(
                8.0,
                vec![
                    style::card_title("Checks").into(),
                    t.badge(&page.checks_badge()),
                ],
            )
            .into(),
        ];
        for c in &page.checks {
            children.push(
                Grid::new()
                    .columns([GridLength::Pixel(110.0), GridLength::STAR])
                    .column_spacing(12.0)
                    .children((
                        Grid::new().children([t.badge(&c.badge)]),
                        style::column(
                            0.0,
                            vec![
                                TextBlock::new()
                                    .text(c.title.clone())
                                    .text_wrapping(TextWrapping::Wrap)
                                    .into(),
                                t.caption(c.detail.clone()).into(),
                            ],
                        )
                        .grid_column(1),
                    ))
                    .into(),
            );
        }
        style::card(style::column(10.0, children)).into()
    }

    fn logs_card(&self, page: &DiagPage, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let s = &self.diag;
        let mut actions: Vec<View> = Vec::new();
        if let Some(system) = page.logs.system {
            actions.push(
                CheckBox::new()
                    .is_checked(s.system_logs)
                    .content(system)
                    .on_is_checked_changed(ctx.callback(|on: Option<bool>| {
                        msg(DiagMsg::SystemLogs(on.unwrap_or_default()))
                    }))
                    .into(),
            );
        }
        actions.push(
            Button::new()
                .is_enabled(!s.logs_loading)
                .on_click(ctx.message(msg(DiagMsg::LoadLogs)))
                .content(if s.logs_loading {
                    "Loading…"
                } else if s.logs.is_some() {
                    "Reload"
                } else {
                    "Load logs"
                })
                .into(),
        );
        let mut children: Vec<View> = vec![
            style::card_title("Recent logs").into(),
            t.secondary(page.logs.intro).into(),
            style::row(12.0, actions).into(),
        ];
        if let Some(logs) = &s.logs {
            let key = "diag-logs";
            let copied = self.copied.as_deref() == Some(key);
            let text = logs.clone();
            children.push(t.code(
                logs,
                copied,
                ctx.callback(move |()| Msg::Copy(key.into(), text.clone())),
            ));
        }
        style::card(style::column(10.0, children)).into()
    }

    pub(crate) fn diag_view(&self, ctx: &ViewContext<Self>) -> View {
        let t = self.theme;
        let s = &self.diag;
        let page = s.page.as_deref();
        let copied = self.copied.as_deref() == Some(COPY_KEY);
        let mut actions: Vec<View> = Vec::new();
        if let Some(e) = &s.error {
            actions.push(
                TextBlock::new()
                    .text(e.clone())
                    .foreground(t.tone(Tone::Danger))
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
            );
        }
        actions.push(
            Button::new()
                .is_enabled(!s.loading)
                .on_click(ctx.message(msg(DiagMsg::Refresh)))
                .content(if s.loading {
                    "Checking…"
                } else {
                    "Run again"
                })
                .into(),
        );
        actions.push(
            Button::new()
                .is_enabled(page.is_some())
                .on_click(ctx.message(Msg::Copy(
                    COPY_KEY.into(),
                    page.map_or_default(DiagPage::export),
                )))
                .content(if copied { "Copied" } else { "Copy report" })
                .into(),
        );
        let description = "Status details for troubleshooting. Key material and tokens are left \
                           out, so the report can be shared.";
        let Some(page) = page else {
            return style::page(t, "Diagnostics", description, actions, Vec::new());
        };

        // Narrow cards sit side by side, two to a row; wide ones take a row of their own.
        let mut content: Vec<View> = vec![self.checks_card(page)];
        let mut pending: Vec<View> = Vec::new();
        let flush = |pending: &mut Vec<View>, content: &mut Vec<View>| {
            if pending.is_empty() {
                return;
            }
            let children: Vec<View> = pending
                .drain(..)
                .enumerate()
                .map(|(i, v)| {
                    Grid::new()
                        .grid_column(i32::try_from(i).unwrap_or_default())
                        .children([v])
                        .into()
                })
                .collect();
            content.push(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::STAR])
                    .column_spacing(16.0)
                    .children(children)
                    .into(),
            );
        };
        for card in &page.cards {
            if card.wide {
                flush(&mut pending, &mut content);
                content.push(self.diag_card(card, ctx));
            } else {
                pending.push(self.diag_card(card, ctx));
                if pending.len() == 2 {
                    flush(&mut pending, &mut content);
                }
            }
        }
        flush(&mut pending, &mut content);
        content.push(self.logs_card(page, ctx));
        style::page(t, "Diagnostics", description, actions, content)
    }
}
