//! Shown while debug is on: health checks and the state behind them, for troubleshooting.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use adw::prelude::*;
use ak_agent::{
    diagnostics::Report,
    ui::diagnostics::{Block, Card, Cell as Spans, LogSource, Page, Span},
};
use gtk::glib;

use super::{PageView, header_button};
use crate::{
    ctx::Ctx,
    rt::Bg,
    widgets::{self, PageFrame},
};

pub(crate) struct Diagnostics {
    ctx: Rc<Ctx>,
    frame: PageFrame,
    actions: gtk::Box,
    run: gtk::Button,
    copy: gtk::Button,
    report: RefCell<Option<Page>>,
    system_logs: Cell<bool>,
    logs: gtk::Box,
}

impl Diagnostics {
    pub(crate) fn new(ctx: &Rc<Ctx>) -> Rc<Self> {
        let actions = gtk::Box::builder().spacing(6).build();
        let run = header_button("Run again");
        let copy = header_button("Copy report");
        actions.append(&run);
        actions.append(&copy);
        let this = Rc::new(Self {
            ctx: Rc::clone(ctx),
            frame: PageFrame::new(
                "Status details for troubleshooting. Key material and tokens are left out, so the \
                 report can be shared.",
            ),
            actions,
            run,
            copy,
            report: RefCell::default(),
            system_logs: Cell::new(false),
            logs: gtk::Box::new(gtk::Orientation::Vertical, 0),
        });
        this.run.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| this.refresh()
        ));
        this.copy.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |btn| this.copy_report(btn)
        ));
        this
    }

    fn copy_report(&self, btn: &gtk::Button) {
        let Some(report) = self.report.borrow().as_ref().map(Page::export) else {
            return;
        };
        btn.clipboard().set_text(&report);
        btn.set_label("Copied");
        glib::timeout_add_local_once(
            Duration::from_millis(1500),
            glib::clone!(
                #[weak]
                btn,
                move || btn.set_label("Copy report")
            ),
        );
    }

    fn checks(page: &Page) -> adw::PreferencesGroup {
        let g = adw::PreferencesGroup::builder().title("Checks").build();
        g.set_header_suffix(Some(&widgets::badge(&page.checks_badge())));
        for c in &page.checks {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&c.title))
                .subtitle(glib::markup_escape_text(&c.detail))
                .build();
            row.add_prefix(&widgets::badge(&c.badge));
            g.add(&row);
        }
        g
    }

    /// The cell's text as markup; its badges go to the end of the row.
    fn markup(cell: &Spans) -> String {
        cell.iter()
            .filter_map(|s| match s {
                Span::Text(t) | Span::Muted(t) => Some(glib::markup_escape_text(t).to_string()),
                Span::Code(t) => Some(format!("<tt>{}</tt>", glib::markup_escape_text(t))),
                Span::Error(t) => Some(format!(
                    "<span foreground=\"#e01b24\">{}</span>",
                    glib::markup_escape_text(t)
                )),
                Span::Badge(_) => None,
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn row(title: &str, subtitle: &str, cells: &[Spans]) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(title)
            .subtitle(subtitle)
            .subtitle_selectable(true)
            .build();
        for s in cells.iter().flatten() {
            if let Span::Badge(b) = s {
                row.add_suffix(&widgets::badge(b));
            }
        }
        row
    }

    /// Tables become rows titled by their first column, which also fits narrow windows.
    fn table_row(headers: &[String], cells: &[Spans]) -> adw::ActionRow {
        let subtitle = cells
            .iter()
            .enumerate()
            .skip(1)
            .map(|(i, c)| (headers.get(i), Self::markup(c)))
            .filter(|(_, text)| !text.is_empty())
            .map(|(header, text)| match header {
                Some(h) => format!("{}: {text}", glib::markup_escape_text(h)),
                None => text,
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self::row(
            &cells.first().map_or_default(Self::markup),
            &subtitle,
            cells,
        )
    }

    fn card(card: &Card) -> adw::PreferencesGroup {
        let g = adw::PreferencesGroup::builder().title(&card.title).build();
        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        for block in &card.blocks {
            match block {
                Block::Intro(t) => body.append(&widgets::text(t, &["dim-label"])),
                Block::Error(t) => body.append(&widgets::text(t, &["error"])),
                Block::Heading(t) => body.append(&widgets::text(t, &["heading"])),
                Block::List(items) => {
                    let list = widgets::boxed_list();
                    for (label, cell) in items {
                        let row = Self::row(
                            &glib::markup_escape_text(label),
                            &Self::markup(cell),
                            std::slice::from_ref(cell),
                        );
                        row.add_css_class("property");
                        list.append(&row);
                    }
                    body.append(&list);
                }
                Block::Table { headers, rows } => {
                    let list = widgets::boxed_list();
                    for cells in rows {
                        list.append(&Self::table_row(headers, cells));
                    }
                    body.append(&list);
                }
                Block::Code { summary, text } => body.append(
                    &gtk::Expander::builder()
                        .label(summary)
                        .child(&widgets::code_block(text))
                        .build(),
                ),
            }
        }
        g.add(&body);
        g
    }

    fn logs_group(self: &Rc<Self>, source: &LogSource) -> adw::PreferencesGroup {
        let g = adw::PreferencesGroup::builder()
            .title("Recent logs")
            .description(source.intro)
            .build();
        let load = gtk::Button::builder()
            .label("Load logs")
            .valign(gtk::Align::Center)
            .build();
        g.set_header_suffix(Some(&load));
        if let Some(label) = source.system {
            let row = adw::SwitchRow::builder()
                .title(label)
                .active(self.system_logs.get())
                .build();
            row.connect_active_notify(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |r| this.system_logs.set(r.is_active())
            ));
            g.add(&row);
        }
        self.logs.set_margin_top(12);
        g.add(&self.logs);
        load.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |btn| {
                btn.set_sensitive(false);
                btn.set_label("Loading...");
                let system = this.system_logs.get();
                glib::spawn_future_local(glib::clone!(
                    #[weak]
                    this,
                    #[weak]
                    btn,
                    async move {
                        let text = match Bg::run(ak_agent::diagnostics::logs(system)).await {
                            Ok(t) if t.is_empty() => {
                                "No log lines in the last 15 minutes.".to_owned()
                            }
                            Ok(t) => t,
                            Err(e) => format!("Failed: {e:#}"),
                        };
                        widgets::clear(&this.logs);
                        let code = widgets::code_block(&text);
                        let scroll = gtk::ScrolledWindow::builder()
                            .child(&code)
                            .max_content_height(420)
                            .propagate_natural_height(true)
                            .build();
                        this.logs.append(&scroll);
                        btn.set_label("Reload");
                        btn.set_sensitive(true);
                    }
                ));
            }
        ));
        g
    }

    fn render(self: &Rc<Self>) {
        self.frame.clear();
        let report = self.report.borrow();
        let Some(page) = report.as_ref() else {
            return;
        };
        self.frame.add(&Self::checks(page));
        let (wide, narrow): (Vec<_>, Vec<_>) = page.cards.iter().partition(|c| c.wide);
        for pair in narrow.chunks(2) {
            let b = gtk::Box::builder().spacing(24).homogeneous(true).build();
            for c in pair {
                b.append(&Self::card(c));
            }
            self.frame.add(&b);
        }
        for c in wide {
            self.frame.add(&Self::card(c));
        }
        self.frame.add(&self.logs_group(&page.logs));
    }
}

impl PageView for Diagnostics {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn actions(&self) -> Option<gtk::Widget> {
        Some(self.actions.clone().upcast())
    }

    fn refresh(self: Rc<Self>) {
        self.run.set_sensitive(false);
        self.run.set_label("Checking...");
        let agent = self.ctx.agent.clone();
        glib::spawn_future_local(async move {
            let page = Bg::run(async move { Page::new(&Report::gather(&agent).await) }).await;
            *self.report.borrow_mut() = Some(page);
            self.run.set_label("Run again");
            self.run.set_sensitive(true);
            self.render();
        });
    }
}
