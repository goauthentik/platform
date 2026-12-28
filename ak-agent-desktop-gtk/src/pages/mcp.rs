//! How to add `ak mcp` to AI clients.

use std::rc::Rc;

use adw::prelude::*;
use ak_agent::ui::mcp::{Client, Inline, clients};
use gtk::glib;

use super::PageView;
use crate::widgets::{self, PageFrame};

pub(crate) struct Mcp {
    frame: PageFrame,
    clients: Vec<Client>,
    steps: gtk::Box,
}

impl Mcp {
    pub(crate) fn new() -> Rc<Self> {
        let this = Rc::new(Self {
            frame: PageFrame::new(
                "The authentik CLI includes an MCP server (`ak mcp`) that lets AI agents access \
                 your applications on your behalf.",
            ),
            clients: clients(),
            steps: gtk::Box::new(gtk::Orientation::Vertical, 12),
        });
        this.build();
        this
    }

    fn build(self: &Rc<Self>) {
        let group = adw::PreferencesGroup::builder()
            .title("Connect a client")
            .build();
        let b = gtk::Box::new(gtk::Orientation::Vertical, 12);
        b.append(&widgets::markup(
            &widgets::rich("Make sure `ak` is on your `PATH`, then add it to your client:"),
            &["dim-label"],
        ));
        b.append(&widgets::markup(
            &widgets::rich(
                "To use a specific profile, add `-p <profile>` to the command (e.g. `ak mcp -p \
                 work`). Without `-p`, the currently active profile is used.",
            ),
            &["dim-label"],
        ));

        // Linked toggle buttons, scrolling sideways in narrow windows.
        let linked = gtk::Box::builder()
            .css_classes(["linked"])
            .halign(gtk::Align::Start)
            .build();
        let mut first: Option<gtk::ToggleButton> = None;
        for (i, c) in self.clients.iter().enumerate() {
            let btn = gtk::ToggleButton::builder()
                .label(c.name)
                .active(i == 0)
                .build();
            btn.set_group(first.as_ref());
            btn.connect_toggled(glib::clone!(
                #[weak(rename_to = this)]
                self,
                move |b| {
                    if b.is_active() {
                        this.show(i);
                    }
                }
            ));
            first.get_or_insert_with(|| btn.clone());
            linked.append(&btn);
        }
        let scroller = gtk::ScrolledWindow::builder()
            .child(&linked)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        b.append(&scroller);
        b.append(&self.steps);
        group.add(&b);
        self.frame.add(&group);
        self.show(0);
    }

    fn show(&self, index: usize) {
        widgets::clear(&self.steps);
        let Some(c) = self.clients.get(index) else {
            return;
        };
        if let Some(install) = &c.install {
            let btn = gtk::Button::builder()
                .label(format!("Install in {}", c.name))
                .halign(gtk::Align::Start)
                .css_classes(["suggested-action", "pill"])
                .build();
            let uri = install.clone();
            btn.connect_clicked(move |_| widgets::open_uri(&uri));
            self.steps.append(&btn);
        }
        for (n, step) in (1_u32..).zip(&c.steps) {
            let row = gtk::Box::builder().spacing(10).build();
            row.append(
                &gtk::Label::builder()
                    .label(format!("{n}."))
                    .valign(gtk::Align::Start)
                    .css_classes(["dim-label", "numeric"])
                    .build(),
            );
            let body = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .hexpand(true)
                .build();
            let text: String = step
                .iter()
                .map(|part| match part {
                    Inline::Text(t) => glib::markup_escape_text(t).to_string(),
                    Inline::Code(t) => format!("<tt>{}</tt>", glib::markup_escape_text(t)),
                    Inline::Strong(t) => format!("<b>{}</b>", glib::markup_escape_text(t)),
                    Inline::Snippet(_) => String::new(),
                })
                .collect();
            body.append(&widgets::markup(&text, &[]));
            if let Some(Inline::Snippet(s)) = step.last() {
                body.append(&widgets::code_block(s));
            }
            row.append(&body);
            self.steps.append(&row);
        }
        self.steps.append(&widgets::markup(
            &format!(
                "For more details, see the <a href=\"{}\">{} documentation</a>.",
                glib::markup_escape_text(c.docs),
                glib::markup_escape_text(c.name)
            ),
            &["dim-label", "caption"],
        ));
    }
}

#[expect(clippy::missing_trait_methods, reason = "no header bar buttons")]
impl PageView for Mcp {
    fn root(&self) -> gtk::Widget {
        self.frame.root.clone().upcast()
    }

    fn refresh(self: Rc<Self>) {}
}
